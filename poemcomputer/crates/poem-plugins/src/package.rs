//! Portable package normalization. Inspection never executes package code.
use crate::{PluginError, PluginManifest};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Component, Path, PathBuf};

pub const AGENT_PLUGIN_SCHEMA: &str = "https://agent-plugins.org/schemas/1.0.0/plugin.schema.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginRuntime {
    Declarative,
    Wasm,
    Node,
    Python,
    Native,
    Java,
    Dotnet,
    /// Old manifests retain their existing entry and builder behavior.
    Legacy,
}

impl PluginRuntime {
    pub fn is_process(self) -> bool {
        matches!(
            self,
            Self::Node | Self::Python | Self::Native | Self::Java | Self::Dotnet
        )
    }
}

pub(crate) fn invalid(reason: impl Into<String>) -> PluginError {
    PluginError::InvalidInput {
        reason: reason.into(),
    }
}

/// Resolve an existing asset, rejecting lexical traversal and symlink/junction escapes.
pub fn resolve_package_asset(root: &Path, relative: &str) -> Result<PathBuf, PluginError> {
    let path = Path::new(relative);
    if relative.is_empty()
        || relative.contains(':')
        || relative.contains('\\')
        || path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err(invalid(format!(
            "plugin asset must be a relative package path: {relative}"
        )));
    }
    let root = root
        .canonicalize()
        .map_err(|e| invalid(format!("resolve plugin root: {e}")))?;
    let resolved = root
        .join(path)
        .canonicalize()
        .map_err(|e| invalid(format!("resolve plugin asset {relative}: {e}")))?;
    if !resolved.starts_with(&root) {
        return Err(invalid(format!("plugin asset escapes package: {relative}")));
    }
    Ok(resolved)
}

pub(crate) fn parse_portable_manifest(
    object: &Map<String, Value>,
) -> Result<PluginManifest, PluginError> {
    if object.get("$schema").and_then(Value::as_str) != Some(AGENT_PLUGIN_SCHEMA) {
        return Err(invalid("unsupported Agent Plugins schema version"));
    }
    let name = object
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("portable plugin requires name"))?;
    if name.is_empty()
        || name.len() > 64
        || name.contains("--")
        || name.contains("..")
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-' || c == b'.')
        || !name.as_bytes()[0].is_ascii_alphanumeric()
        || !name.as_bytes()[name.len() - 1].is_ascii_alphanumeric()
    {
        return Err(invalid("invalid portable plugin name"));
    }
    for key in [
        "version",
        "description",
        "homepage",
        "repository",
        "license",
    ] {
        if object.get(key).is_some_and(|v| !v.is_string()) {
            return Err(invalid(format!("portable field {key} must be a string")));
        }
    }
    if let Some(author) = object.get("author") {
        let author = author
            .as_object()
            .ok_or_else(|| invalid("portable author must be an object"))?;
        for key in ["name", "email", "url"] {
            if author.get(key).is_some_and(|v| !v.is_string()) {
                return Err(invalid("invalid author field"));
            }
        }
    }
    if object
        .get("keywords")
        .is_some_and(|v| !v.as_array().is_some_and(|a| a.iter().all(Value::is_string)))
    {
        return Err(invalid("keywords must be a string array"));
    }
    let extensions = object
        .get("extensions")
        .map(|v| {
            v.as_object()
                .ok_or_else(|| invalid("extensions must be an object"))
        })
        .transpose()?;
    let poem = extensions.and_then(|e| e.get("com.poem"));
    let poem = poem
        .map(|v| {
            v.as_object()
                .ok_or_else(|| invalid("com.poem must be an object"))
        })
        .transpose()?;
    let mut normalized = Map::new();
    normalized.insert("name".into(), Value::String(name.into()));
    for key in ["version", "description", "author", "keywords", "icon"] {
        if let Some(value) = object.get(key) {
            normalized.insert(key.into(), value.clone());
        }
    }
    // OpenAI's extension object is authoritative; a file overlay is applied by discovery only when absent.
    if let Some(openai) = extensions.and_then(|e| e.get("com.openai")) {
        let openai = openai
            .as_object()
            .ok_or_else(|| invalid("com.openai must be an object"))?;
        for key in [
            "commands",
            "agents",
            "skills",
            "hooks",
            "mcpServers",
            "settings",
        ] {
            if let Some(value) = openai.get(key) {
                normalized.insert(key.into(), value.clone());
            }
        }
    }
    let mut runtime = PluginRuntime::Declarative;
    if let Some(poem) = poem {
        if poem
            .get("apiVersion")
            .is_some_and(|v| v.as_str() != Some("1"))
        {
            return Err(invalid("unsupported Poem plugin API version"));
        }
        for key in [
            "commands",
            "agents",
            "skills",
            "hooks",
            "mcpServers",
            "lspServers",
            "settings",
            "userConfig",
            "permissions",
            "tools",
            "dependencies",
            "optionalDependencies",
            "storageSchemaVersion",
            "minHostVersion",
            "requiredCapabilities",
            "min_host_version",
            "capabilities",
            "icon",
            "ui",
            "type",
            "i18n",
        ] {
            if let Some(value) = poem.get(key) {
                normalized.insert(key.into(), value.clone());
            }
        }
        if let Some(host) = poem.get("runtime") {
            let host = host
                .as_object()
                .ok_or_else(|| invalid("runtime must be an object"))?;
            runtime = match host.get("kind").and_then(Value::as_str) {
                Some("declarative") => PluginRuntime::Declarative,
                Some("wasm") => PluginRuntime::Wasm,
                Some("node") => PluginRuntime::Node,
                Some("python") => PluginRuntime::Python,
                Some("native") | Some("rust") => PluginRuntime::Native,
                Some("java") => PluginRuntime::Java,
                Some("dotnet") => PluginRuntime::Dotnet,
                _ => return Err(invalid("unsupported plugin runtime")),
            };
            if runtime != PluginRuntime::Declarative {
                let entry = if runtime.is_process() {
                    crate::process_host::select_entry(runtime, host)?
                } else {
                    host.get("entry")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .ok_or_else(|| invalid("executable runtime requires entry"))?
                        .to_owned()
                };
                normalized.insert("entry".into(), Value::String(entry));
                if runtime.is_process() {
                    if normalized.contains_key("mcpServers") {
                        return Err(invalid(
                            "process runtime owns mcpServers; use a declarative MCP package for multiple hosts",
                        ));
                    }
                    if normalized
                        .get("tools")
                        .and_then(Value::as_array)
                        .is_some_and(|v| !v.is_empty())
                    {
                        return Err(invalid(
                            "process runtime discovers tools through MCP tools/list; remove static tools",
                        ));
                    }
                    normalized.insert(
                        "mcpServers".into(),
                        crate::process_host::declaration(name, runtime, host)?,
                    );
                }
            }
        }
    }
    // Poem versioned dependencies use an id -> minimum-version map, while
    // upstream declarative manifests use a dependency-reference array.
    let versioned_dependencies = if normalized.get("dependencies").is_some_and(Value::is_object) {
        let value = normalized.remove("dependencies").unwrap();
        let dependencies: std::collections::BTreeMap<String, String> =
            serde_json::from_value(value)
                .map_err(|e| invalid(format!("invalid versioned plugin dependencies: {e}")))?;
        for (id, version) in &dependencies {
            crate::validate_plugin_name(id)?;
            if version.trim().is_empty() {
                return Err(invalid("dependency version cannot be empty"));
            }
        }
        dependencies
    } else {
        Default::default()
    };
    let mut manifest = PluginManifest::parse_manifest_text(&Value::Object(normalized).to_string())?;
    for (id, range) in versioned_dependencies {
        if manifest
            .dependencies
            .insert(id.clone(), range.clone())
            .is_some_and(|previous| previous != range)
        {
            return Err(invalid(format!("conflicting dependency ranges for {id}")));
        }
    }
    manifest.runtime = runtime;
    if runtime == PluginRuntime::Declarative {
        manifest.entry.clear();
    }
    manifest.validate()?;
    Ok(manifest)
}

/// A standalone SKILL.md is a package without an executable entry or install script.
pub(crate) fn standalone_skill_manifest(root: &Path) -> Result<PluginManifest, PluginError> {
    use sha2::{Digest, Sha256};
    let name = root
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| invalid("skill directory has no package name"))?;
    let id = if crate::validate_plugin_name(name).is_ok()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        name.to_string()
    } else {
        format!("skill-{:x}", Sha256::digest(name.as_bytes()))
    };
    let mut manifest = PluginManifest::new(id, "0.0.0", "skill", Vec::new())?;
    manifest.runtime = PluginRuntime::Declarative;
    manifest.entry.clear();
    manifest.skills = vec![".".into()];
    manifest.description = "Standalone text skill".into();
    Ok(manifest)
}

/// Lifecycle adapter for text/MCP packages. Executable contributions run through
/// the shared tool and MCP registries, never through this metadata-only adapter.
pub(crate) struct DeclarativePlugin(pub crate::DiscoveredPlugin);

impl crate::Plugin for DeclarativePlugin {
    fn name(&self) -> &str {
        &self.0.manifest.id
    }
    fn version(&self) -> &str {
        &self.0.manifest.version
    }
    fn tools(&self) -> Vec<crate::ToolDeclaration> {
        Vec::new()
    }
    fn permissions(&self) -> Vec<crate::PermissionRequest> {
        Vec::new()
    }
    fn on_load(&mut self) -> Result<(), PluginError> {
        self.0.manifest.validate()?;
        if !crate::verify_integrity(&self.0)? {
            return Err(invalid("declarative package manifest is missing"));
        }
        Ok(())
    }
    fn on_unload(&mut self) -> Result<(), PluginError> {
        Ok(())
    }
    fn execute_tool(
        &self,
        tool_name: &str,
        _: &std::collections::BTreeMap<String, String>,
    ) -> Result<crate::ToolExecutionResult, PluginError> {
        Err(PluginError::ExecutionFailed {
            reason: format!(
                "declarative package has no executable tool {tool_name}; use its Skill or MCP contribution"
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn portable_needs_no_executable() {
        let manifest = PluginManifest::parse_manifest_text(&format!(
            r#"{{"$schema":"{AGENT_PLUGIN_SCHEMA}","name":"text.tools"}}"#
        ))
        .unwrap();
        assert_eq!(manifest.runtime, PluginRuntime::Declarative);
        assert!(manifest.entry.is_empty());
    }
    #[test]
    fn rejects_invalid_schema_and_types() {
        for json in [
            r#"{"$schema":"unknown","name":"x"}"#,
            &format!(r#"{{"$schema":"{AGENT_PLUGIN_SCHEMA}","name":"x","extensions":[]}}"#),
            &format!(r#"{{"$schema":"{AGENT_PLUGIN_SCHEMA}","name":"X"}}"#),
        ] {
            assert!(PluginManifest::parse_manifest_text(json).is_err());
        }
    }
    #[test]
    fn rejects_traversal_and_absolute_assets() {
        let root = tempfile::tempdir().unwrap();
        for path in ["../outside", "C:/secret", "/secret", "\\\\server\\share"] {
            assert!(resolve_package_asset(root.path(), path).is_err());
        }
    }
}
