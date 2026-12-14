//! PVIX portable plugin packages. A PVIX file is a ZIP archive with a `pvix.json` manifest.
use crate::{PluginError, PluginManifest};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

pub const PVIX_EXTENSION: &str = "pvix";
pub const PVIX_MANIFEST: &str = "pvix.json";
pub const PVIX_FORMAT: &str = "poem.pvix";
pub const PVIX_VERSION: u32 = 1;
// Keep a platform-sized sentinel for compatibility with callers that expose this constant.
// PVIX archives no longer impose a finite file-count ceiling; byte and descriptor limits remain.
pub const MAX_PVIX_FILES: usize = usize::MAX;
pub const MAX_PVIX_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_PVIX_DESCRIPTOR_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PvixManifest {
    pub format: String,
    pub format_version: u32,
    pub id: String,
    pub name: String,
    pub display_name: String,
    pub version: String,
    #[serde(
        default,
        alias = "minHostVersion",
        skip_serializing_if = "Option::is_none"
    )]
    pub min_host_version: Option<String>,
    #[serde(default, rename = "requiredCapabilities")]
    pub required_capabilities: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default = "default_runtime")]
    pub runtime: String,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    pub plugin_type: Option<String>,
    #[serde(default)]
    pub entry: Option<String>,
    #[serde(default)]
    pub mcp_config: Option<String>,
    #[serde(default)]
    pub prompts: Vec<String>,
    #[serde(default)]
    pub dependencies: std::collections::BTreeMap<String, String>,
    #[serde(default, rename = "optionalDependencies")]
    pub optional_dependencies: std::collections::BTreeMap<String, String>,
    #[serde(
        default,
        rename = "storageSchemaVersion",
        skip_serializing_if = "Option::is_none"
    )]
    pub storage_schema_version: Option<u32>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default)]
    pub ui: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

fn default_runtime() -> String {
    "native".to_string()
}

impl PvixManifest {
    pub fn new(id: impl Into<String>, version: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            format: PVIX_FORMAT.into(),
            format_version: PVIX_VERSION,
            name: id.clone(),
            display_name: id.clone(),
            id,
            version: version.into(),
            description: String::new(),
            author: String::new(),
            license: String::new(),
            homepage: None,
            repository: None,
            keywords: Vec::new(),
            runtime: default_runtime(),
            plugin_type: None,
            min_host_version: None,
            required_capabilities: Vec::new(),
            entry: None,
            mcp_config: None,
            prompts: Vec::new(),
            dependencies: Default::default(),
            optional_dependencies: Default::default(),
            storage_schema_version: None,
            permissions: Vec::new(),
            capabilities: Vec::new(),
            ui: None,
            icon: None,
        }
    }

    pub fn from_plugin_manifest(manifest: &PluginManifest) -> Self {
        let mut result = Self::new(manifest.id.clone(), manifest.version.clone());
        result.display_name = manifest
            .ui
            .as_ref()
            .and_then(|ui| ui.get("title"))
            .and_then(serde_json::Value::as_str)
            .filter(|title| !title.trim().is_empty())
            .unwrap_or(&manifest.id)
            .to_string();
        result.min_host_version = manifest.min_host_version.clone();
        result.required_capabilities = manifest.required_capabilities.clone();
        result.keywords = manifest.tags.clone();
        result.description = manifest.description.clone();
        result.author = manifest.author.clone();
        result.plugin_type = manifest.software.then(|| "software".into());
        result.runtime = format!("{:?}", manifest.runtime).to_ascii_lowercase();
        result.entry = (!manifest.entry.is_empty()).then(|| manifest.entry.clone());
        result.dependencies = manifest.dependencies.clone();
        result.optional_dependencies = manifest.optional_dependencies.clone();
        result.storage_schema_version = manifest.storage_schema_version;
        result.permissions = manifest.permissions.clone();
        result.capabilities = manifest.capabilities.clone();
        result.ui = manifest.ui.clone();
        result.icon = manifest.icon.clone();
        result
    }

    pub fn validate(&self) -> Result<(), PluginError> {
        if self
            .storage_schema_version
            .is_some_and(|version| version == 0 || version > 1_000_000)
        {
            return Err(invalid("Invalid PVIX storageSchemaVersion"));
        }
        for (id, range) in &self.optional_dependencies {
            crate::manifest::validate_dependency_ref(id)?;
            crate::manifest::dependency_version_matches("0.0.0", range)?;
            if self.dependencies.contains_key(id)
                || crate::dependency_graph::matches_id(&self.id, id)
            {
                return Err(invalid(format!(
                    "invalid optional dependency {id}: required overlap or self reference"
                )));
            }
        }
        crate::manifest::parse_plugin_version(&self.version)?;
        crate::host_contract::validate_requirements(&self.required_capabilities)?;
        if let Some(version) = &self.min_host_version {
            crate::manifest::parse_plugin_version(version)?;
        }
        if self
            .plugin_type
            .as_deref()
            .is_some_and(|kind| !matches!(kind, "software" | "mcp" | "skill" | "extension"))
        {
            return Err(invalid("invalid PVIX plugin type"));
        }
        if self.format != PVIX_FORMAT || self.format_version != PVIX_VERSION {
            return Err(invalid("unsupported PVIX format version"));
        }
        if self.id.trim().is_empty()
            || self.name.trim().is_empty()
            || self.version.trim().is_empty()
        {
            return Err(invalid("PVIX id, name and version are required"));
        }
        if self.id.contains('/') || self.id.contains('\\') || self.id.contains("..") {
            return Err(invalid("invalid PVIX plugin id"));
        }
        for capability in &self.capabilities {
            if capability.trim().is_empty()
                || capability.len() > 64
                || !capability
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
            {
                return Err(invalid(format!("invalid PVIX capability: {capability}")));
            }
        }
        if let Some(ui) = &self.ui {
            crate::manifest::validate_ui_declaration(ui)?;
        }
        if self
            .mcp_config
            .as_deref()
            .is_some_and(|path| !is_safe_relative(path))
        {
            return Err(invalid("PVIX mcp_config must be a relative path"));
        }
        if self
            .entry
            .as_deref()
            .is_some_and(|path| !is_safe_relative(path))
        {
            return Err(invalid("PVIX entry must be a relative path"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PvixInspection {
    pub manifest: PvixManifest,
    pub files: usize,
    pub bytes: u64,
    pub sha256: String,
}

fn invalid(reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput {
        reason: reason.into(),
    }
}
fn io_error(action: &str, error: impl std::fmt::Display) -> PluginError {
    invalid(format!("{action}: {error}"))
}
fn is_safe_relative(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty()
        && !p.is_absolute()
        && !path.contains(':')
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}
pub(crate) fn normalize_zip_path(name: &str) -> Result<String, PluginError> {
    let name = name.replace('\\', "/");
    if !is_safe_relative(&name) {
        return Err(invalid(format!("unsafe PVIX archive path: {name}")));
    }
    let components = name
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>();
    if components.is_empty()
        || components.iter().any(|part| {
            let device = part
                .split('.')
                .next()
                .unwrap_or_default()
                .to_ascii_uppercase();
            part.ends_with([' ', '.'])
                || part
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '<' | '>' | '"' | '|' | '?' | '*'))
                || matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || (device.len() == 4
                    && (device.starts_with("COM") || device.starts_with("LPT"))
                    && matches!(device.as_bytes()[3], b'1'..=b'9'))
        })
    {
        return Err(invalid(format!("non-portable PVIX archive path: {name}")));
    }
    Ok(components.join("/"))
}

pub fn read_manifest(path: &Path) -> Result<PvixManifest, PluginError> {
    let file = File::open(path).map_err(|e| io_error("open PVIX", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| io_error("read PVIX archive", e))?;
    let entry = archive
        .by_name(PVIX_MANIFEST)
        .map_err(|e| io_error("PVIX manifest is missing", e))?;
    if entry.size() > MAX_PVIX_DESCRIPTOR_BYTES as u64 {
        return Err(invalid("PVIX manifest is too large"));
    }
    let mut bytes = Vec::new();
    entry
        .take((MAX_PVIX_DESCRIPTOR_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|e| io_error("read PVIX manifest", e))?;
    if bytes.len() > MAX_PVIX_DESCRIPTOR_BYTES {
        return Err(invalid("PVIX manifest is too large"));
    }
    let text = String::from_utf8(bytes).map_err(|_| invalid("pvix.json is not UTF-8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let manifest: PvixManifest =
        serde_json::from_str(&text).map_err(|e| invalid(format!("invalid pvix.json: {e}")))?;
    manifest.validate()?;
    Ok(manifest)
}

pub fn inspect_archive(path: &Path) -> Result<PvixInspection, PluginError> {
    let file = File::open(path).map_err(|e| io_error("open PVIX", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| io_error("read PVIX archive", e))?;
    let mut bytes: u64 = 0;
    let mut has_manifest = false;
    let mut names = std::collections::BTreeSet::new();
    let mut embedded = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| io_error("read PVIX entry", e))?;
        let name = normalize_zip_path(entry.name())?;
        if entry
            .unix_mode()
            .is_some_and(|mode| mode & 0o170000 == 0o120000)
        {
            return Err(invalid("PVIX symbolic links are not supported"));
        }
        if !names.insert(name.to_ascii_lowercase()) {
            return Err(invalid(format!(
                "duplicate or case-colliding PVIX entry: {name}"
            )));
        }
        if matches!(
            name.as_str(),
            "plugin.json"
                | ".poem-plugin/plugin.json"
                | ".claude-plugin/plugin.json"
                | ".codex-plugin/plugin.json"
                | "plugin.toml"
        ) {
            if entry.size() > crate::manifest::MAX_PLUGIN_MANIFEST_BYTES as u64 {
                return Err(invalid("Plugin manifest exceeds 8 MiB"));
            }
            let text = crate::manifest::read_manifest_stream(&mut entry)?;
            let plugin = if name.ends_with(".toml") {
                crate::discovery::parse_toml_manifest(&text)?
            } else {
                PluginManifest::parse_manifest_text(&text)?
            };
            embedded.push(plugin);
        }
        if name == PVIX_MANIFEST {
            has_manifest = true;
        }
        bytes = bytes.saturating_add(entry.size());
        if bytes > MAX_PVIX_BYTES {
            return Err(invalid("PVIX is too large"));
        }
    }
    if !has_manifest {
        return Err(invalid("PVIX manifest is missing"));
    }
    let mut manifest = read_manifest(path)?;
    let mut normalized = None;
    for plugin in embedded {
        if plugin.id != manifest.id || plugin.version != manifest.version {
            return Err(invalid(
                "PVIX identity/version conflicts with embedded plugin manifest",
            ));
        }
        if manifest
            .plugin_type
            .as_deref()
            .is_some_and(|kind| (kind == "software") != plugin.software)
        {
            return Err(invalid(
                "PVIX lifecycle conflicts with embedded plugin manifest",
            ));
        }
        let actual = PvixManifest::from_plugin_manifest(&plugin);
        let declaration = (
            actual.runtime.clone(),
            actual.entry.clone(),
            actual.permissions.clone(),
            actual.capabilities.clone(),
            actual.dependencies.clone(),
            actual.ui.clone(),
            plugin.software,
            actual.min_host_version.clone(),
            actual.required_capabilities.clone(),
            actual.optional_dependencies.clone(),
            actual.storage_schema_version,
        );
        if normalized
            .as_ref()
            .is_some_and(|previous| previous != &declaration)
        {
            return Err(invalid("PVIX embedded runtime declarations conflict"));
        }
        normalized = Some(declaration);
        // Inspection and discovery expose the same effective declaration.
        if manifest
            .min_host_version
            .as_ref()
            .is_some_and(|required| Some(required) != actual.min_host_version.as_ref())
        {
            return Err(invalid(
                "PVIX minimum host version conflicts with embedded manifest",
            ));
        }
        if !manifest.required_capabilities.is_empty()
            && manifest.required_capabilities != actual.required_capabilities
        {
            return Err(invalid(
                "PVIX required host capabilities conflict with embedded manifest",
            ));
        }
        manifest.required_capabilities = actual.required_capabilities;
        manifest.min_host_version = actual.min_host_version;
        manifest.runtime = actual.runtime;
        manifest.entry = actual.entry;
        manifest.permissions = actual.permissions;
        manifest.capabilities = actual.capabilities;
        manifest.dependencies = actual.dependencies;
        if !manifest.optional_dependencies.is_empty()
            && manifest.optional_dependencies != actual.optional_dependencies
        {
            return Err(invalid(
                "PVIX optional dependencies conflict with embedded manifest",
            ));
        }
        manifest.optional_dependencies = actual.optional_dependencies;
        if manifest.storage_schema_version.is_some()
            && manifest.storage_schema_version != actual.storage_schema_version
        {
            return Err(invalid(
                "PVIX storage schema conflicts with embedded manifest",
            ));
        }
        manifest.storage_schema_version = actual.storage_schema_version;
        manifest.ui = actual.ui;
        manifest.icon = actual.icon.or(manifest.icon);
        manifest.plugin_type = actual.plugin_type;
    }
    let mut file = File::open(path).map_err(|e| io_error("open PVIX", e))?;
    let mut hasher = Sha256::new();
    let mut buf = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| io_error("hash PVIX", e))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(PvixInspection {
        manifest,
        files: archive.len(),
        bytes,
        sha256: format!("{:x}", hasher.finalize()),
    })
}

pub fn extract_archive(path: &Path, destination: &Path) -> Result<PvixManifest, PluginError> {
    // Inspect and extract an immutable private snapshot, not a path that another
    // process can replace between validation and extraction.
    let mut snapshot =
        tempfile::NamedTempFile::new().map_err(|e| io_error("create PVIX snapshot", e))?;
    let input = File::open(path).map_err(|e| io_error("open PVIX", e))?;
    let limit = MAX_PVIX_BYTES + 16 * 1024 * 1024;
    if std::io::copy(&mut input.take(limit + 1), &mut snapshot)
        .map_err(|e| io_error("snapshot PVIX", e))?
        > limit
    {
        return Err(invalid("PVIX archive is too large"));
    }
    extract_snapshot(snapshot.path(), destination)
}

fn extract_snapshot(path: &Path, destination: &Path) -> Result<PvixManifest, PluginError> {
    let inspection = inspect_archive(path)?;
    if destination.exists() {
        let metadata = fs::symlink_metadata(destination)
            .map_err(|e| io_error("inspect PVIX destination", e))?;
        if metadata.file_type().is_symlink()
            || !metadata.is_dir()
            || fs::read_dir(destination)
                .map_err(|e| io_error("inspect PVIX destination", e))?
                .next()
                .is_some()
        {
            return Err(invalid(
                "PVIX extraction requires an empty, non-symlink directory",
            ));
        }
    }
    fs::create_dir_all(destination).map_err(|e| io_error("create PVIX destination", e))?;
    let file = File::open(path).map_err(|e| io_error("open PVIX", e))?;
    let mut archive = ZipArchive::new(file).map_err(|e| io_error("read PVIX archive", e))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| io_error("read PVIX entry", e))?;
        let name = normalize_zip_path(entry.name())?;
        let target = destination.join(&name);
        if entry.is_dir() {
            fs::create_dir_all(&target).map_err(|e| io_error("create PVIX directory", e))?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| io_error("create PVIX parent", e))?;
        }
        let mut output = File::create(&target).map_err(|e| io_error("write PVIX file", e))?;
        std::io::copy(&mut entry, &mut output).map_err(|e| io_error("extract PVIX file", e))?;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode(mode & 0o777))
                .map_err(|e| io_error("restore PVIX file mode", e))?;
        }
    }
    let plugin_json = destination.join("plugin.json");
    let legacy_manifest = [
        ".poem-plugin/plugin.json",
        ".claude-plugin/plugin.json",
        ".codex-plugin/plugin.json",
        "plugin.toml",
    ]
    .iter()
    .any(|path| destination.join(path).is_file());
    if !plugin_json.exists() && !legacy_manifest {
        let manifest = &inspection.manifest;
        let mut extension = serde_json::json!({
            "dependencies": manifest.dependencies, "optionalDependencies": manifest.optional_dependencies, "permissions": manifest.permissions,
            "requiredCapabilities": manifest.required_capabilities,
            "capabilities": manifest.capabilities
        });
        if let Some(version) = manifest.storage_schema_version {
            extension["storageSchemaVersion"] = serde_json::json!(version);
        }
        if let Some(version) = &manifest.min_host_version {
            extension["minHostVersion"] = serde_json::json!(version);
        }
        if let Some(icon) = &manifest.icon {
            extension["icon"] = icon.clone().into();
        }
        if let Some(ui) = &manifest.ui {
            extension["ui"] = ui.clone();
        }
        if let Some(kind) = &manifest.plugin_type {
            extension["type"] = kind.clone().into();
        }
        if let Some(mcp_config) = &manifest.mcp_config {
            extension["mcpServers"] =
                serde_json::json!([format!("./{}", mcp_config.trim_start_matches("./"))]);
        }
        if destination.join("SKILL.md").is_file() {
            extension["skills"] = serde_json::json!(["./SKILL.md"]);
        }
        if let Some(entry) = &manifest.entry {
            if manifest.runtime == "declarative" {
                // Declarative manifests may carry a legacy default entry name.
            } else {
                if manifest.mcp_config.is_some() {
                    return Err(invalid(
                        "PVIX entry and mcp_config are ambiguous without plugin.json",
                    ));
                }
                match manifest.runtime.as_str() {
                    "node" | "python" | "native" | "rust" | "java" | "dotnet" => {
                        extension["runtime"] = serde_json::json!({"kind":manifest.runtime,"entry":entry,"protocol":"mcp"});
                    }
                    _ => {
                        return Err(invalid(
                            "executable PVIX requires a plugin.json describing its runtime and tools",
                        ));
                    }
                }
            }
        }
        let value = serde_json::json!({"$schema": crate::package::AGENT_PLUGIN_SCHEMA,
            "name": manifest.id, "version": manifest.version, "description": manifest.description,
            "author": {"name":manifest.author}, "keywords":manifest.keywords,
            "extensions":{"com.poem":extension}});
        // Verify the generated declaration before installing any generated metadata.
        PluginManifest::parse_manifest_text(&value.to_string())?;
        let data = serde_json::to_vec_pretty(&value)
            .map_err(|e| invalid(format!("serialize extracted plugin manifest: {e}")))?;
        fs::write(plugin_json, data).map_err(|e| io_error("write extracted plugin manifest", e))?;
    }
    Ok(inspection.manifest)
}

pub fn pack_directory(
    source: &Path,
    output: &Path,
    manifest: &PvixManifest,
) -> Result<PvixInspection, PluginError> {
    manifest.validate()?;
    if !source.is_dir() {
        return Err(invalid("PVIX source must be a directory"));
    }
    if output.exists() {
        return Err(invalid(format!(
            "PVIX output already exists: {}",
            output.display()
        )));
    }
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|e| io_error("create PVIX output directory", e))?;
        let parent = parent
            .canonicalize()
            .map_err(|e| io_error("resolve PVIX output", e))?;
        let source = source
            .canonicalize()
            .map_err(|e| io_error("resolve PVIX source", e))?;
        if parent.starts_with(source) {
            return Err(invalid("PVIX output must be outside its source directory"));
        }
    }
    let file = File::create(output).map_err(|e| io_error("create PVIX", e))?;
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let manifest_json = serde_json::to_vec_pretty(manifest)
        .map_err(|e| invalid(format!("serialize pvix.json: {e}")))?;
    writer
        .start_file(PVIX_MANIFEST, options)
        .map_err(|e| io_error("write pvix.json", e))?;
    writer
        .write_all(&manifest_json)
        .map_err(|e| io_error("write pvix.json", e))?;
    let mut paths = Vec::new();
    collect_files(source, source, &mut paths)?;
    for (relative, absolute) in paths {
        let name = relative.to_string_lossy().replace('\\', "/");
        let mut input = File::open(&absolute).map_err(|e| io_error("read PVIX source", e))?;
        #[cfg(unix)]
        let options = {
            use std::os::unix::fs::PermissionsExt;
            options.unix_permissions(
                fs::metadata(&absolute)
                    .map_err(|e| io_error("read PVIX file mode", e))?
                    .permissions()
                    .mode()
                    & 0o777,
            )
        };
        writer
            .start_file(&name, options)
            .map_err(|e| io_error("write PVIX file", e))?;
        std::io::copy(&mut input, &mut writer).map_err(|e| io_error("write PVIX file", e))?;
    }
    writer.finish().map_err(|e| io_error("finish PVIX", e))?;
    inspect_archive(output)
}

fn collect_files(
    root: &Path,
    current: &Path,
    files: &mut Vec<(PathBuf, PathBuf)>,
) -> Result<(), PluginError> {
    for item in fs::read_dir(current).map_err(|e| io_error("scan PVIX source", e))? {
        let item = item.map_err(|e| io_error("scan PVIX source", e))?;
        let path = item.path();
        let name = item.file_name();
        let name = name.to_string_lossy();
        if matches!(
            name.as_ref(),
            ".git" | "target" | "__pycache__" | ".pytest_cache"
        ) {
            continue;
        }
        if item
            .file_type()
            .map_err(|e| io_error("inspect PVIX source", e))?
            .is_symlink()
        {
            return Err(invalid(format!(
                "PVIX source cannot contain symbolic links: {}",
                path.display()
            )));
        }
        if path.is_dir() {
            collect_files(root, &path, files)?;
        } else if path.is_file() {
            let relative = path
                .strip_prefix(root)
                .map_err(|e| invalid(e.to_string()))?
                .to_path_buf();
            files.push((relative, path));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pvix_manifest_budget_matches_directory_manifest_limit() {
        let source = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        let mut header = PvixManifest::new("large-declaration", "1.0.0");
        header.runtime = "declarative".into();
        let archive = output.path().join("large.pvix");
        let mut manifest = serde_json::json!({"$schema":crate::package::AGENT_PLUGIN_SCHEMA,
            "name":"large-declaration","version":"1.0.0","description":"x".repeat(2*1024*1024),
            "extensions":{"com.poem":{"runtime":{"kind":"declarative"}}}});
        fs::write(source.path().join("plugin.json"), manifest.to_string()).unwrap();
        pack_directory(source.path(), &archive, &header).unwrap();
        inspect_archive(&archive).unwrap();
        manifest["description"] = "x"
            .repeat(crate::manifest::MAX_PLUGIN_MANIFEST_BYTES)
            .into();
        fs::write(source.path().join("plugin.json"), manifest.to_string()).unwrap();
        let archive = output.path().join("oversized.pvix");
        assert!(
            pack_directory(source.path(), &archive, &header)
                .unwrap_err()
                .to_string()
                .contains("exceeds 8 MiB")
        );
        let mut writer = ZipWriter::new(File::create(&archive).unwrap());
        writer
            .start_file(PVIX_MANIFEST, SimpleFileOptions::default())
            .unwrap();
        writer
            .write_all(serde_json::to_string(&header).unwrap().as_bytes())
            .unwrap();
        writer
            .start_file("plugin.json", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(manifest.to_string().as_bytes()).unwrap();
        writer.finish().unwrap();
        assert!(
            inspect_archive(&archive)
                .unwrap_err()
                .to_string()
                .contains("exceeds 8 MiB")
        );
    }

    #[test]
    fn pvix_manifest_budget_preserves_descriptor_limit_and_accepts_bom() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("descriptor.pvix");
        let mut header = PvixManifest::new("descriptor", "1.0.0");
        header.runtime = "declarative".into();
        for oversized in [false, true] {
            if oversized {
                header.description = "x".repeat(MAX_PVIX_DESCRIPTOR_BYTES);
            }
            let mut writer = ZipWriter::new(File::create(&path).unwrap());
            writer
                .start_file(PVIX_MANIFEST, SimpleFileOptions::default())
                .unwrap();
            write!(
                writer,
                "\u{feff}{}",
                serde_json::to_string(&header).unwrap()
            )
            .unwrap();
            writer.finish().unwrap();
            assert_eq!(read_manifest(&path).is_ok(), !oversized);
        }
    }
    #[test]
    fn zip_paths_normalize_aliases_and_reject_windows_device_names() {
        assert_eq!(normalize_zip_path("a/./b").unwrap(), "a/b");
        for name in [
            "NUL.txt",
            "con",
            "a/COM1.exe",
            "a/name.",
            "a/name ",
            "a/na?me",
        ] {
            assert!(normalize_zip_path(name).is_err(), "{name}");
        }
    }
    #[test]
    fn generated_process_manifest_preserves_software_lifecycle_and_node_dependencies() {
        let source = tempfile::tempdir().unwrap();
        fs::create_dir_all(source.path().join("node_modules/echo")).unwrap();
        fs::write(
            source.path().join("node_modules/echo/index.js"),
            "module.exports = 1;",
        )
        .unwrap();
        fs::write(source.path().join("host.mjs"), "// host").unwrap();
        let mut manifest = PvixManifest::new("software-echo", "1.0.0");
        manifest.runtime = "node".into();
        manifest.entry = Some("host.mjs".into());
        manifest.plugin_type = Some("software".into());
        manifest.min_host_version = Some("3.0.0".into());
        manifest.required_capabilities = vec!["sdk:1".into(), "method:chat.send".into()];
        manifest.capabilities = vec!["page".into()];
        manifest.icon = Some("assets/icon.png".into());
        manifest.ui = Some(serde_json::json!({"route":"Echo"}));
        let output = tempfile::tempdir().unwrap();
        let archive = output.path().join("software.pvix");
        pack_directory(source.path(), &archive, &manifest).unwrap();
        let destination = output.path().join("unpacked");
        extract_archive(&archive, &destination).unwrap();
        let plugin = crate::PluginDiscovery::discover_plugin_dir(&destination).unwrap();
        assert!(plugin.manifest.software);
        assert_eq!(plugin.manifest.min_host_version.as_deref(), Some("3.0.0"));
        assert_eq!(
            plugin.manifest.required_capabilities,
            vec!["sdk:1", "method:chat.send"]
        );
        assert_eq!(plugin.manifest.runtime, crate::package::PluginRuntime::Node);
        assert_eq!(plugin.manifest.capabilities, vec!["page"]);
        assert_eq!(plugin.manifest.icon.as_deref(), Some("assets/icon.png"));
        assert!(destination.join("node_modules/echo/index.js").is_file());
    }

    #[test]
    fn legacy_manifests_and_root_skills_survive_pvix_roundtrip() {
        for legacy in [true, false] {
            let source = tempfile::tempdir().unwrap();
            fs::write(source.path().join("SKILL.md"), "A root skill").unwrap();
            if legacy {
                fs::create_dir_all(source.path().join(".claude-plugin")).unwrap();
                fs::write(
                    source.path().join(".claude-plugin/plugin.json"),
                    r#"{"name":"legacy","version":"1.0.0"}"#,
                )
                .unwrap();
            }
            let mut manifest =
                PvixManifest::new(if legacy { "legacy" } else { "root-skill" }, "1.0.0");
            manifest.runtime = "declarative".into();
            let output = tempfile::tempdir().unwrap();
            let archive = output.path().join("test.pvix");
            pack_directory(source.path(), &archive, &manifest).unwrap();
            let destination = output.path().join("unpacked");
            extract_archive(&archive, &destination).unwrap();
            let plugin = crate::PluginDiscovery::discover_plugin_dir(&destination).unwrap();
            assert_eq!(plugin.manifest.id, manifest.id);
            assert_eq!(destination.join("plugin.json").exists(), !legacy);
            if !legacy {
                assert_eq!(
                    crate::service::inspect_plugin(&plugin, "1.5.0")
                        .skills
                        .len(),
                    1
                );
            }
        }
    }

    #[test]
    fn manifest_round_trip() {
        let manifest = PvixManifest::new("kicad", "1.0.0");
        let json = serde_json::to_string(&manifest).unwrap();
        assert_eq!(
            serde_json::from_str::<PvixManifest>(&json).unwrap(),
            manifest
        );
    }

    #[test]
    fn package_inspect_and_extract_is_safe() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("mcp.json"), "{\"type\":\"stdio\"}").unwrap();
        let mut manifest = PvixManifest::new("demo-mcp", "1.2.3");
        manifest.runtime = "mcp".into();
        manifest.mcp_config = Some("mcp.json".into());
        let output_dir = tempfile::tempdir().unwrap();
        let archive = output_dir.path().join("demo.pvix");
        let inspection = pack_directory(root.path(), &archive, &manifest).unwrap();
        assert_eq!(inspection.manifest.id, "demo-mcp");
        let destination = root.path().join("out");
        extract_archive(&archive, &destination).unwrap();
        assert!(destination.join("mcp.json").is_file());
        assert!(destination.join("plugin.json").is_file());
    }

    #[test]
    fn capability_and_ui_metadata_are_validated() {
        let mut manifest = PvixManifest::new("poemscience", "1.0.0");
        manifest.capabilities = vec!["page".into(), "workflow".into()];
        manifest.ui = Some(serde_json::json!({
            "route": "PoemScience",
            "navigation": "product-rail"
        }));
        assert!(manifest.validate().is_ok());

        manifest.capabilities = vec!["page/unsafe".into()];
        assert!(manifest.validate().is_err());

        manifest.capabilities.clear();
        manifest.ui = Some(serde_json::json!("PoemScience"));
        assert!(manifest.validate().is_err());
    }
}
