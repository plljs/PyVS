//! Native, read-only legacy recovery evidence. This never authorizes repair,
//! rewrites a journal, adopts an old writer or releases the execution fence.
use crate::{CliContext, plugin::index_revision};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
};

const MAX_JOURNALS: usize = 64;
const MAX_JOURNAL: u64 = 32 * 1024 * 1024;
const MAX_TOTAL_JOURNALS: u64 = 32 * 1024 * 1024;
const MAX_PAYLOAD_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PAYLOAD_FILES: usize = 20_000;
const MAX_PACKAGES: usize = 512;
type Result<T> = std::result::Result<T, &'static str>;
#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepairPreview {
    pub schema_version: u32,
    pub apply_available: bool,
    pub current_state_consistent: bool,
    pub store_id: Option<String>,
    pub workspace_id: Option<String>,
    pub settings_context_id: Option<String>,
    pub index_revision: Option<String>,
    pub dependency_revision: Option<String>,
    pub review_token: Option<String>,
    pub reasons: Vec<String>,
    pub records: Vec<RecordPreview>,
}
#[derive(Default, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordPreview {
    pub journal_id: String,
    pub journal_sha256: String,
    pub kind: String,
    pub legacy_version: Option<u32>,
    pub phase: Option<String>,
    pub layout: Option<String>,
    pub settings_revisions: BTreeMap<String, String>,
    pub packages: Vec<PackagePreview>,
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_membership: Option<String>,
    #[serde(skip)]
    enabled_settings: BTreeSet<String>,
    #[serde(skip)]
    affected_plugins: BTreeSet<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Payload {
    content_sha256: String,
    receipt_sha256: Option<String>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackagePreview {
    pub plugin_id: Option<String>,
    pub version: Option<String>,
    pub slot: String,
    pub present: bool,
    pub content_sha256: Option<String>,
    pub receipt_sha256: Option<String>,
    pub reasons: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Single {
    version: u32,
    target: PathBuf,
    recovery: PathBuf,
    staging: PathBuf,
    old_fingerprint: Option<String>,
    new_fingerprint: Option<String>,
    config: Option<Value>,
    index: Option<Vec<u8>>,
    index_digest: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingV2 {
    path: PathBuf,
    id: String,
    previous: Option<Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingV3 {
    path: PathBuf,
    id: String,
    before: poem_config::commands::PluginSettingSnapshot,
    writes: Vec<poem_config::commands::PluginSettingSnapshot>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    version: u32,
    transaction_id: String,
    store: PathBuf,
    phase: Phase,
    plan_sha256: String,
    entries: Vec<GroupEntry>,
    index_before: Option<Vec<u8>>,
    index_before_sha256: Option<String>,
    index_after_sha256: String,
    settings: Option<GroupSettings>,
}
#[derive(Clone, Copy, Deserialize)]
enum Phase {
    Prepared,
    Committed,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupEntry {
    id: String,
    target: String,
    staging: String,
    recovery: String,
    failed: String,
    old: Option<Payload>,
    new: Payload,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GroupSettings {
    path: PathBuf,
    before: BTreeMap<String, poem_config::commands::PluginSettingSnapshot>,
    desired_forward: BTreeMap<String, poem_config::commands::PluginSettingSnapshot>,
    writes: BTreeMap<String, Vec<poem_config::commands::PluginSettingSnapshot>>,
}
#[derive(Default)]
struct Budget {
    bytes: u64,
    files: usize,
    packages: usize,
}
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn hash_json(value: &impl Serialize) -> Result<String> {
    Ok(hash(
        &serde_json::to_vec(value).map_err(|_| "snapshot_serialization_failed")?,
    ))
}
fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.@".contains(&b))
}
// Array values are enabled component names/paths, not plugin identities.
// Keep their actual settings schema, with bounded input, and never export them.
fn setting_value(value: &Option<Value>) -> bool {
    value.as_ref().is_none_or(|v| {
        v.is_boolean()
            || v.as_array().is_some_and(|a| {
                a.len() <= 256
                    && a.iter()
                        .all(|v| v.as_str().is_some_and(|s| s.len() <= 4096))
            })
    })
}
fn setting_snapshot(value: &poem_config::commands::PluginSettingSnapshot) -> bool {
    setting_value(&value.value)
        && (value.token == "initial" || uuid::Uuid::parse_str(&value.token).is_ok())
}
fn unsafe_metadata(meta: &fs::Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}
pub(crate) fn checked(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute()
        || path.as_os_str().as_encoded_bytes().len() > 32768
        || path
            .components()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
    {
        return Err("unsafe_path");
    }
    check_ancestors(path, |part| fs::symlink_metadata(part))?;
    if path.exists() {
        fs::canonicalize(path).map_err(|_| "path_canonicalization_failed")
    } else {
        let parent = checked(path.parent().ok_or("unsafe_path")?)?;
        Ok(parent.join(path.file_name().ok_or("unsafe_path")?))
    }
}
fn check_ancestors(
    path: &Path,
    mut metadata: impl FnMut(&Path) -> std::io::Result<fs::Metadata>,
) -> Result<()> {
    // Check parents before children so a junction cannot be traversed merely
    // to inspect a descendant that will subsequently be rejected.
    for part in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        match metadata(part) {
            Ok(m) if unsafe_metadata(&m) => return Err("unsafe_reparse_path"),
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return Err("path_metadata_unavailable"),
        }
    }
    Ok(())
}
fn lexical_key(path: &Path) -> Result<PathBuf> {
    if !path.is_absolute()
        || path.as_os_str().as_encoded_bytes().len() > 32768
        || path
            .components()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
    {
        return Err("unsafe_path");
    }
    let clean = path.components().collect::<PathBuf>();
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if !matches!(clean.components().next(),Some(Component::Prefix(prefix)) if matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)|Prefix::UNC(..)|Prefix::VerbatimUNC(..)))
        {
            return Err("unsafe_path");
        }
        for component in clean.components() {
            if let Component::Normal(name) = component {
                let name = name.to_str().ok_or("unsafe_path")?;
                if name.contains(':') {
                    return Err("unsafe_path");
                }
                let base = name
                    .trim_end_matches([' ', '.'])
                    .split('.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_uppercase();
                let numbered = base
                    .strip_prefix("COM")
                    .or_else(|| base.strip_prefix("LPT"))
                    .is_some_and(|suffix| {
                        matches!(
                            suffix,
                            "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                        )
                    });
                if numbered
                    || matches!(
                        base.as_str(),
                        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
                    )
                {
                    return Err("unsafe_path");
                }
            }
        }
        let text = clean.to_str().ok_or("unsafe_path")?.replace('/', "\\");
        let text = if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
            format!("\\\\{rest}")
        } else {
            text.strip_prefix("\\\\?\\").unwrap_or(&text).to_owned()
        };
        // Do not fold directory names: Windows can host case-sensitive trees.
        // Drive letters and the verbatim prefix are spelling aliases only.
        let text = if text.as_bytes().get(1) == Some(&b':') {
            format!("{}{}", text[..1].to_ascii_lowercase(), &text[1..])
        } else {
            text
        };
        Ok(PathBuf::from(text))
    }
    #[cfg(not(windows))]
    {
        Ok(clean)
    }
}
pub(crate) fn lexically_same(path: &Path, expected: &Path) -> Result<bool> {
    Ok(lexical_key(path)? == lexical_key(expected)?)
}
fn child_with_check(
    root: &Path,
    path: &Path,
    parent: &Path,
    check: impl FnOnce(&Path) -> Result<PathBuf>,
) -> Result<PathBuf> {
    lexical_key(path)?;
    if !lexically_same(path.parent().ok_or("journal_path_outside_layout")?, parent)?
        || !lexical_key(parent)?.starts_with(lexical_key(root)?)
    {
        return Err("journal_path_outside_layout");
    }
    let path = check(path)?;
    if path.parent() != Some(parent) || !path.starts_with(root) {
        return Err("journal_path_outside_layout");
    }
    Ok(path)
}
fn child(root: &Path, path: &Path, parent: &Path) -> Result<PathBuf> {
    child_with_check(root, path, parent, checked)
}
fn bytes(path: &Path, limit: u64) -> Result<Option<Vec<u8>>> {
    checked(path)?;
    match fs::symlink_metadata(path) {
        Ok(meta) if !meta.is_file() => return Err("metadata_not_regular"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("metadata_unavailable"),
        _ => (),
    }
    let mut data = vec![];
    File::open(path)
        .map_err(|_| "metadata_unavailable")?
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|_| "metadata_read_failed")?;
    if data.len() as u64 > limit {
        return Err("metadata_budget_exceeded");
    }
    Ok(Some(data))
}
fn walk(
    root: &Path,
    directory: &Path,
    hasher: &mut Sha256,
    budget: &mut Budget,
    depth: usize,
) -> Result<()> {
    if depth > 64 {
        return Err("package_depth_budget_exceeded");
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(directory).map_err(|_| "package_unreadable")? {
        budget.files += 1;
        if budget.files > MAX_PAYLOAD_FILES {
            return Err("package_scan_budget_exceeded");
        }
        entries.push(entry.map_err(|_| "package_unreadable")?);
    }
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|_| "package_metadata_unavailable")?;
        if unsafe_metadata(&meta) {
            return Err("unsafe_package_reparse_path");
        }
        if directory == root && entry.file_name() == poem_plugins::install_receipt::FILE_NAME {
            continue;
        }
        let relative = path
            .strip_prefix(root)
            .map_err(|_| "unsafe_path")?
            .to_string_lossy()
            .replace('\\', "/");
        if meta.is_dir() {
            hasher.update(b"D\0");
            hasher.update(relative.as_bytes());
            walk(root, &path, hasher, budget, depth + 1)?;
        } else if meta.is_file() {
            hasher.update(b"F\0");
            hasher.update(relative.as_bytes());
            hasher.update(meta.len().to_le_bytes());
            let mut file = File::open(&path).map_err(|_| "package_unreadable")?;
            let mut buffer = [0; 65536];
            let mut actual = 0u64;
            loop {
                let n = file.read(&mut buffer).map_err(|_| "package_read_failed")?;
                if n == 0 {
                    break;
                }
                actual = actual.saturating_add(n as u64);
                budget.bytes = budget.bytes.saturating_add(n as u64);
                if budget.bytes > MAX_PAYLOAD_BYTES {
                    return Err("package_hash_budget_exceeded");
                }
                hasher.update(&buffer[..n]);
            }
            if actual != meta.len() {
                return Err("package_changed_during_preview");
            }
        } else {
            return Err("package_entry_not_regular");
        }
    }
    Ok(())
}
fn capture(path: &Path, budget: &mut Budget) -> Result<Option<Payload>> {
    checked(path)?;
    if !path.exists() {
        return Ok(None);
    }
    if !path.is_dir() {
        return Err("package_not_directory");
    }
    let mut digest = Sha256::new();
    walk(path, path, &mut digest, budget, 0)?;
    Ok(Some(Payload {
        content_sha256: format!("{:x}", digest.finalize()),
        receipt_sha256: bytes(&path.join(poem_plugins::install_receipt::FILE_NAME), 16384)?
            .map(|data| hash(&data)),
    }))
}
fn package(
    path: &Path,
    slot: &str,
    budget: &mut Budget,
) -> Result<(
    PackagePreview,
    Option<Payload>,
    Option<poem_plugins::DiscoveredPlugin>,
)> {
    if budget.packages >= MAX_PACKAGES {
        return Err("package_count_budget_exceeded");
    }
    budget.packages += 1;
    let payload = capture(path, budget)?;
    let mut out = PackagePreview {
        plugin_id: None,
        version: None,
        slot: slot.into(),
        present: payload.is_some(),
        content_sha256: payload.as_ref().map(|p| p.content_sha256.clone()),
        receipt_sha256: payload.as_ref().and_then(|p| p.receipt_sha256.clone()),
        reasons: vec![],
    };
    if payload.is_none() {
        return Ok((out, None, None));
    }
    for name in [
        "plugin.json",
        "plugin.toml",
        ".poem-plugin/plugin.json",
        ".claude-plugin/plugin.json",
        ".codex-plugin/plugin.json",
        "SKILL.md",
    ] {
        if fs::symlink_metadata(path.join(name)).is_ok_and(|m| m.len() > 1024 * 1024) {
            return Err("package_manifest_budget_exceeded");
        }
    }
    let plugin = match poem_plugins::PluginDiscovery::discover_plugin_dir(path) {
        Ok(p) => p,
        Err(_) => {
            out.reasons.push("invalid_current_manifest".into());
            return Ok((out, payload, None));
        }
    };
    if !id(&plugin.manifest.id) || plugin.manifest.version.len() > 256 {
        return Err("invalid_manifest_identity");
    }
    out.plugin_id = Some(plugin.manifest.id.clone());
    out.version = Some(plugin.manifest.version.clone());
    if poem_plugins::service::validate_package_assets(&plugin).is_err() {
        out.reasons.push("invalid_current_assets".into());
    }
    if poem_plugins::install_receipt::verify(
        path,
        &plugin.manifest.id,
        &plugin.manifest.version,
        &payload.as_ref().unwrap().content_sha256,
    )
    .is_err()
    {
        out.reasons
            .push("current_receipt_verification_failed".into());
    }
    Ok((out, payload, Some(plugin)))
}
fn settings(
    path: &Path,
    expected: Option<&Path>,
    ids: &[String],
    out: &mut RecordPreview,
) -> Result<()> {
    if ids.len() > 128 || ids.iter().any(|value| !id(value)) {
        return Err("invalid_setting_identity");
    }
    let expected = expected.ok_or("different_settings_context")?;
    if !lexically_same(path, expected)? {
        return Err("different_settings_context");
    }
    let path = checked(path)?;
    if checked(expected)? != path {
        return Err("different_settings_context");
    }
    let snapshots = poem_config::commands::read_plugin_setting_snapshots(&path, ids)
        .map_err(|_| "settings_snapshot_unavailable")?;
    for (id, snapshot) in ids.iter().zip(snapshots) {
        let enabled = match &snapshot.value {
            None | Some(Value::Bool(false)) => false,
            Some(Value::Bool(true)) => true,
            Some(Value::Array(items))
                if items.len() <= 256
                    && items
                        .iter()
                        .all(|v| v.as_str().is_some_and(|s| s.len() <= 4096)) =>
            {
                !items.is_empty()
            }
            _ => return Err("invalid_current_plugin_setting"),
        };
        if enabled {
            out.enabled_settings.insert(id.clone());
        }
        out.settings_revisions
            .insert(id.clone(), hash_json(&snapshot)?);
    }
    Ok(())
}
/// Include canonical identities and matching enabledPlugins aliases even when
/// the old journal did not change settings. Only keys/hashes enter the report.
fn affected_settings(expected: Option<&Path>, out: &mut RecordPreview) -> Result<()> {
    let Some(path) = expected else { return Ok(()) };
    let path = checked(path)?;
    let mut affected = out.affected_plugins.clone();
    affected.extend(
        out.packages
            .iter()
            .filter_map(|package| package.plugin_id.clone()),
    );
    affected.extend(out.settings_revisions.keys().cloned());
    if affected.is_empty() {
        return Ok(());
    }
    if affected.len() > 128 {
        return Err("affected_settings_budget_exceeded");
    }
    let before = bytes(&path, 4 * 1024 * 1024)?;
    let value: Value = serde_json::from_slice(before.as_deref().unwrap_or(b"{}"))
        .map_err(|_| "invalid_current_settings")?;
    let root = value.as_object().ok_or("invalid_current_settings")?;
    let mut selected = affected.clone();
    let mut consider = |name: &str| -> Result<()> {
        if affected.iter().any(|plugin| {
            poem_plugins::dependency_graph::matches_id(plugin, name)
                || poem_plugins::dependency_graph::matches_id(name, plugin)
        }) {
            if !id(name) {
                return Err("invalid_setting_identity");
            }
            selected.insert(name.into());
            if selected.len() > 128 {
                return Err("affected_settings_budget_exceeded");
            }
        }
        Ok(())
    };
    match root.get("enabledPlugins") {
        None => {}
        Some(Value::Object(entries)) => {
            if entries.len() > 4096 {
                return Err("settings_membership_budget_exceeded");
            }
            for name in entries.keys() {
                consider(name)?;
            }
        }
        Some(Value::Array(entries)) => {
            if entries.len() > 4096 {
                return Err("settings_membership_budget_exceeded");
            }
            for name in entries {
                consider(name.as_str().ok_or("invalid_current_settings")?)?;
            }
        }
        _ => return Err("invalid_current_settings"),
    }
    let ids = selected.into_iter().collect::<Vec<_>>();
    out.settings_revisions.clear();
    out.enabled_settings.clear();
    settings(&path, Some(&path), &ids, out)?;
    if bytes(&path, 4 * 1024 * 1024)? != before {
        return Err("settings_changed_during_preview");
    }
    out.settings_membership = Some(hash_json(&ids)?);
    out.affected_plugins = affected;
    Ok(())
}
fn index_consistent(
    index: Option<&Value>,
    plugin: &poem_plugins::DiscoveredPlugin,
    target: &Path,
) -> Result<()> {
    // An absent index is the supported directory-discovery mode. An existing
    // malformed/mismatching index is never silently replaced by discovery.
    let Some(index) = index else { return Ok(()) };
    let plugins = index
        .get("plugins")
        .and_then(Value::as_object)
        .ok_or("current_index_invalid")?;
    let mut matches = 0usize;
    for (name, entries) in plugins {
        if !poem_plugins::dependency_graph::matches_id(&plugin.manifest.id, name) {
            continue;
        }
        let entries = entries.as_array().ok_or("current_index_invalid")?;
        if entries.len() > 256 {
            return Err("current_index_entry_budget_exceeded");
        }
        for entry in entries {
            matches += 1;
            let path = entry
                .get("installPath")
                .and_then(Value::as_str)
                .ok_or("current_index_invalid")?;
            let parent = target.parent().ok_or("current_index_invalid")?;
            let path = child(parent, Path::new(path), parent)?;
            if path != target
                || entry.get("version").and_then(Value::as_str)
                    != Some(plugin.manifest.version.as_str())
            {
                return Err("current_index_package_mismatch");
            }
        }
    }
    if matches != 1 {
        return Err("current_index_identity_missing_or_ambiguous");
    }
    Ok(())
}
fn index_does_not_reference(index: Option<&Value>, target: &Path) -> Result<()> {
    let Some(index) = index else { return Ok(()) };
    let entries = index
        .get("plugins")
        .and_then(Value::as_object)
        .ok_or("current_index_invalid")?;
    if entries.len() > 256 {
        return Err("current_index_entry_budget_exceeded");
    }
    for versions in entries.values() {
        let versions = versions.as_array().ok_or("current_index_invalid")?;
        if versions.len() > 256 {
            return Err("current_index_entry_budget_exceeded");
        }
        for entry in versions {
            let path = entry
                .get("installPath")
                .and_then(Value::as_str)
                .ok_or("current_index_invalid")?;
            let parent = target.parent().ok_or("current_index_invalid")?;
            if child(parent, Path::new(path), parent)? == target {
                return Err("current_index_references_missing_package");
            }
        }
    }
    Ok(())
}
/// Bind the current managed dependency universe as well as the affected targets.
/// No discovery recursion, network access, activation or plugin execution occurs.
fn dependency_snapshot(
    store: &Path,
    index: Option<&Value>,
    targets: &BTreeSet<String>,
    budget: &mut Budget,
) -> Result<String> {
    if targets.is_empty() {
        return hash_json(&Vec::<String>::new());
    }
    let mut installed = Vec::new();
    let mut identities = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut evidence = BTreeMap::new();
    let mut admit = |name: Option<&str>, version: Option<&str>, path: PathBuf| -> Result<()> {
        let path = child(store, &path, store)?;
        if !paths.insert(path.clone()) {
            return Err("dependency_index_path_ambiguous");
        }
        let (summary, payload, plugin) = package(&path, "dependency", budget)?;
        let plugin = plugin.ok_or("dependency_package_missing_or_invalid")?;
        if !summary.reasons.is_empty() {
            return Err("dependency_package_assets_or_receipt_invalid");
        }
        if name.is_some_and(|name| {
            !poem_plugins::dependency_graph::matches_id(&plugin.manifest.id, name)
        }) || version.is_some_and(|version| version != plugin.manifest.version)
        {
            return Err("dependency_index_package_mismatch");
        }
        if !identities.insert(plugin.manifest.id.clone()) {
            return Err("dependency_identity_ambiguous");
        }
        evidence.insert(
            plugin.manifest.id.clone(),
            (
                hash(path.as_os_str().as_encoded_bytes()),
                payload.ok_or("dependency_package_missing_or_invalid")?,
            ),
        );
        installed.push(plugin);
        Ok(())
    };
    if let Some(index) = index {
        let entries = index
            .get("plugins")
            .and_then(Value::as_object)
            .ok_or("current_index_invalid")?;
        if entries.len() > 256 {
            return Err("dependency_index_budget_exceeded");
        }
        for (name, versions) in entries {
            let versions = versions.as_array().ok_or("current_index_invalid")?;
            if versions.len() > 256 {
                return Err("dependency_index_budget_exceeded");
            }
            for entry in versions {
                let raw = entry
                    .get("installPath")
                    .and_then(Value::as_str)
                    .ok_or("current_index_invalid")?;
                let version = entry
                    .get("version")
                    .and_then(Value::as_str)
                    .ok_or("current_index_invalid")?;
                admit(Some(name), Some(version), PathBuf::from(raw))?;
            }
        }
    } else {
        for (count, item) in fs::read_dir(store)
            .map_err(|_| "dependency_directory_unreadable")?
            .enumerate()
        {
            if count >= 1024 {
                return Err("dependency_directory_budget_exceeded");
            }
            let item = item.map_err(|_| "dependency_directory_unreadable")?;
            if item.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let path = checked(&item.path())?;
            if !path.is_dir() {
                continue;
            }
            if [
                "plugin.json",
                "plugin.toml",
                ".poem-plugin/plugin.json",
                ".codex-plugin/plugin.json",
                ".claude-plugin/plugin.json",
                "SKILL.md",
            ]
            .iter()
            .any(|name| path.join(name).exists())
            {
                admit(None, None, path)?;
            }
        }
    }
    drop(admit);
    let graph = poem_plugins::dependency_graph::resolve(
        &installed.iter().map(|p| &p.manifest).collect::<Vec<_>>(),
        None,
        crate::plugin::plugin_host_version(),
    );
    for target in targets {
        let candidates = identities
            .iter()
            .filter(|actual| poem_plugins::dependency_graph::matches_id(actual, target))
            .collect::<Vec<_>>();
        if candidates.len() != 1 || graph.blocked.contains_key(candidates[0]) {
            return Err("dependency_graph_not_ready");
        }
    }
    hash_json(&evidence)
}
fn decode_single(
    data: &[u8],
    store: &Path,
    expected: Option<&Path>,
    budget: &mut Budget,
    index: Option<&Value>,
    out: &mut RecordPreview,
) -> Result<Vec<PathBuf>> {
    let record: Single =
        serde_json::from_slice(data).map_err(|_| "unknown_or_damaged_legacy_schema")?;
    out.legacy_version = Some(record.version);
    if !matches!(record.version, 2 | 3) {
        return Err("not_whitelisted_legacy_version");
    }
    if record
        .index
        .as_ref()
        .is_some_and(|data| data.len() > 4 * 1024 * 1024)
        || record.index.as_ref().map(|data| hash(data)) != record.index_digest
        || record.old_fingerprint.as_ref().is_some_and(|v| !digest(v))
        || record.new_fingerprint.as_ref().is_some_and(|v| !digest(v))
    {
        return Err("legacy_checksum_or_fingerprint_invalid");
    }
    if let Some(config) = record.config {
        if record.version == 2 {
            let setting: SettingV2 =
                serde_json::from_value(config).map_err(|_| "invalid_legacy_settings_schema")?;
            if !setting_value(&setting.previous) {
                return Err("invalid_legacy_settings_value");
            }
            settings(&setting.path, expected, &[setting.id], out)?;
        } else {
            let setting: SettingV3 =
                serde_json::from_value(config).map_err(|_| "invalid_legacy_settings_schema")?;
            if !setting_snapshot(&setting.before)
                || setting.writes.len() > 16
                || setting.writes.iter().any(|v| !setting_snapshot(v))
            {
                return Err("invalid_legacy_settings_revision");
            }
            settings(&setting.path, expected, &[setting.id], out)?;
        }
    }
    let target = child(store, &record.target, store)?;
    let staging = child(store, &record.staging, store)?;
    let recovery = child(store, &record.recovery, &store.join(".trash"))?;
    if target == staging
        || !staging
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(".install-")
    {
        return Err("invalid_legacy_layout");
    }
    let mut values = Vec::new();
    let mut current_plugin = None;
    for (slot, path) in [
        ("target", &target),
        ("staging", &staging),
        ("recovery", &recovery),
    ] {
        let (p, v, plugin) = package(path, slot, budget)?;
        if slot == "target" {
            current_plugin = plugin;
        }
        out.packages.push(p);
        values.push(v.map(|v| v.content_sha256));
    }
    let old = &record.old_fingerprint;
    let new = &record.new_fingerprint;
    if values[1].is_some() && values[1] != *new || values[2].is_some() && values[2] != *old {
        return Err("unrecognized_package_evidence");
    }
    let layout = if values[0] == *old && values[2].is_none() {
        "old"
    } else if new.is_some() && values[0] == *new && values[2] == *old && values[1].is_none() {
        "new"
    } else {
        return Err("partial_or_ambiguous_package_layout");
    };
    out.layout = Some(layout.into());
    if let Some(plugin) = current_plugin {
        index_consistent(index, &plugin, &target)?;
    } else if old.is_none() && layout == "old" {
        index_does_not_reference(index, &target)?;
    } else {
        return Err("current_package_missing");
    }
    Ok(vec![target, staging, recovery])
}
fn decode_group(
    data: &[u8],
    store: &Path,
    expected: Option<&Path>,
    budget: &mut Budget,
    index: Option<&Value>,
    out: &mut RecordPreview,
) -> Result<Vec<PathBuf>> {
    let record: Group =
        serde_json::from_slice(data).map_err(|_| "unknown_or_damaged_legacy_schema")?;
    out.legacy_version = Some(record.version);
    if record.version != 1 {
        return Err("not_whitelisted_legacy_version");
    }
    if !lexically_same(&record.store, store)?
        || checked(&record.store)? != store
        || uuid::Uuid::parse_str(&record.transaction_id).is_err()
        || out.journal_id != format!("group-{}.json", record.transaction_id)
        || !digest(&record.plan_sha256)
        || !digest(&record.index_after_sha256)
        || record
            .index_before
            .as_ref()
            .is_some_and(|v| v.len() > 4 * 1024 * 1024)
        || record.index_before.as_ref().map(|v| hash(v)) != record.index_before_sha256
        || record.entries.is_empty()
        || record.entries.len() > 64
    {
        return Err("invalid_legacy_group_binding");
    }
    out.phase = Some(
        match record.phase {
            Phase::Prepared => "prepared",
            Phase::Committed => "committed",
        }
        .into(),
    );
    if let Some(s) = record.settings {
        if s.before.is_empty()
            || s.before.len() > 128
            || s.before.values().any(|v| !setting_snapshot(v))
            || s.desired_forward.keys().any(|k| !s.before.contains_key(k))
            || s.writes.keys().any(|k| !s.before.contains_key(k))
            || s.desired_forward.values().any(|v| !setting_snapshot(v))
            || s.writes
                .values()
                .any(|values| values.len() > 128 || values.iter().any(|v| !setting_snapshot(v)))
        {
            return Err("invalid_legacy_group_settings");
        }
        settings(
            &s.path,
            expected,
            &s.before.keys().cloned().collect::<Vec<_>>(),
            out,
        )?;
    }
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut paths = Vec::new();
    let mut layouts = BTreeSet::new();
    for (number, entry) in record.entries.iter().enumerate() {
        out.affected_plugins.insert(entry.id.clone());
        if !id(&entry.id)
            || !ids.insert(&entry.id)
            || [
                &entry.target,
                &entry.staging,
                &entry.recovery,
                &entry.failed,
            ]
            .iter()
            .any(|name| {
                !id(name)
                    || Path::new(name)
                        .components()
                        .any(|c| !matches!(c, Component::Normal(_)))
            })
            || !names.insert(entry.target.to_ascii_lowercase())
            || !names.insert(entry.staging.to_ascii_lowercase())
            || !entry.staging.starts_with(".install-")
            || entry.recovery != format!("group-{}-{number}", record.transaction_id)
            || entry.failed != format!("failed-group-{}-{number}", record.transaction_id)
            || !digest(&entry.new.content_sha256)
            || entry
                .new
                .receipt_sha256
                .as_ref()
                .is_some_and(|v| !digest(v))
            || entry.old.as_ref().is_some_and(|p| {
                !digest(&p.content_sha256) || p.receipt_sha256.as_ref().is_some_and(|v| !digest(v))
            })
        {
            return Err("invalid_legacy_group_entry");
        }
        let target = child(store, &store.join(&entry.target), store)?;
        let staging = child(store, &store.join(&entry.staging), store)?;
        let recovery = child(
            store,
            &store.join(".trash").join(&entry.recovery),
            &store.join(".trash"),
        )?;
        let failed = child(
            store,
            &store.join(".trash").join(&entry.failed),
            &store.join(".trash"),
        )?;
        let mut values = Vec::new();
        for (slot, path) in [
            ("target", &target),
            ("staging", &staging),
            ("recovery", &recovery),
            ("failed", &failed),
        ] {
            let (p, v, plugin) = package(path, &format!("{}:{slot}", entry.id), budget)?;
            if slot == "target" {
                if let Some(plugin) = plugin {
                    if plugin.manifest.id != entry.id {
                        return Err("current_manifest_identity_mismatch");
                    }
                    index_consistent(index, &plugin, &target)?;
                } else if entry.old.is_none() && v.is_none() {
                    index_does_not_reference(index, &target)?;
                } else {
                    return Err("current_package_missing");
                }
            }
            out.packages.push(p);
            values.push(v);
        }
        if values[1].as_ref().is_some_and(|v| v != &entry.new)
            || values[2].is_some() && values[2] != entry.old
            || values[3].as_ref().is_some_and(|v| v != &entry.new)
        {
            return Err("unrecognized_package_evidence");
        }
        let state = if values[0] == entry.old && values[2].is_none() {
            "old"
        } else if values[0].as_ref() == Some(&entry.new)
            && values[2] == entry.old
            && values[1].is_none()
            && values[3].is_none()
        {
            "new"
        } else {
            return Err("partial_or_ambiguous_group_layout");
        };
        layouts.insert(state);
        paths.extend([target, staging, recovery, failed]);
    }
    if layouts.len() != 1 {
        return Err("mixed_partial_group");
    }
    let layout = *layouts.iter().next().unwrap();
    if matches!(record.phase, Phase::Committed) && layout != "new" {
        return Err("committed_group_not_forward");
    }
    out.layout = Some(layout.into());
    Ok(paths)
}
/// No lock/config/journal creation. A missing or busy pre-existing store lock is
/// a refusal, not permission to inspect uncoordinated recovery state.
pub fn preview(context: &CliContext) -> RepairPreview {
    let settings = crate::config::get_config_path_for_source(context, None).ok();
    preview_at(
        &crate::runtime::plugin_directory_for_runtime(context),
        &context.workspace_root,
        settings.as_deref(),
    )
}
pub fn preview_at(
    store: &Path,
    workspace: &Path,
    expected_settings: Option<&Path>,
) -> RepairPreview {
    preview_with_lock(store, workspace, expected_settings, None)
}
pub(crate) fn preview_with_held_lock(
    store: &Path,
    workspace: &Path,
    expected_settings: Option<&Path>,
    held_lock: &File,
) -> RepairPreview {
    preview_with_lock(store, workspace, expected_settings, Some(held_lock))
}
fn preview_with_lock(
    store: &Path,
    workspace: &Path,
    expected_settings: Option<&Path>,
    held_lock: Option<&File>,
) -> RepairPreview {
    preview_with_source(store, workspace, expected_settings, held_lock, None)
}
pub(crate) fn preview_archived_with_held_lock(
    store: &Path,
    workspace: &Path,
    expected_settings: Option<&Path>,
    held_lock: &File,
    fence: &crate::plugin_repair_fence::Fence,
    records: &BTreeMap<String, Vec<u8>>,
) -> RepairPreview {
    let bound = crate::plugin_repair_fence::inspect(store, workspace)
        .is_ok_and(|current| current.as_ref() == Some(fence));
    let hashes = records
        .iter()
        .map(|(name, bytes)| (name.clone(), hash(bytes)))
        .collect::<BTreeMap<_, _>>();
    if !bound || hashes != fence.journals {
        return RepairPreview {
            schema_version: 1,
            reasons: vec!["repair_archive_or_fence_changed".into()],
            ..Default::default()
        };
    }
    preview_with_source(
        store,
        workspace,
        expected_settings,
        Some(held_lock),
        Some(records),
    )
}
fn journal_bytes<'a>(
    path: &Path,
    limit: u64,
    archived: Option<&'a BTreeMap<String, Vec<u8>>>,
) -> Result<std::borrow::Cow<'a, [u8]>> {
    if let Some(records) = archived {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("invalid_journal_name")?;
        let data = records.get(name).ok_or("journal_disappeared")?;
        if data.len() as u64 > limit {
            return Err("journal_total_budget_exceeded");
        }
        Ok(std::borrow::Cow::Borrowed(data))
    } else {
        Ok(std::borrow::Cow::Owned(
            bytes(path, limit)?.ok_or("journal_disappeared")?,
        ))
    }
}
fn preview_with_source(
    store: &Path,
    workspace: &Path,
    expected_settings: Option<&Path>,
    held_lock: Option<&File>,
    archived: Option<&BTreeMap<String, Vec<u8>>>,
) -> RepairPreview {
    let mut result = RepairPreview {
        schema_version: 1,
        apply_available: false,
        ..Default::default()
    };
    if let Err(reason) = preview_inner(
        store,
        workspace,
        expected_settings,
        held_lock,
        archived,
        &mut result,
    ) {
        result.reasons.push(reason.into());
    }
    result.current_state_consistent = result.reasons.is_empty()
        && !result.records.is_empty()
        && result.records.iter().all(|record| {
            record.reasons.is_empty()
                && record
                    .packages
                    .iter()
                    .all(|package| package.reasons.is_empty())
        });
    if result.reasons.is_empty() {
        result.review_token = hash_json(&result).ok();
    }
    result
}
fn preview_inner(
    store: &Path,
    workspace: &Path,
    expected_settings: Option<&Path>,
    held_lock: Option<&File>,
    archived: Option<&BTreeMap<String, Vec<u8>>>,
    out: &mut RepairPreview,
) -> Result<()> {
    if archived.is_none() {
        crate::plugin_repair_fence::ensure_clear(store).map_err(|_| "repair_in_progress")?;
    }
    let store = checked(store)?;
    out.store_id = Some(hash(
        poem_plugins::identity::workspace_key(&store)
            .map_err(|_| "invalid_store_identity")?
            .as_bytes(),
    ));
    out.workspace_id = Some(hash(
        poem_plugins::identity::workspace_key(workspace)
            .map_err(|_| "invalid_workspace_identity")?
            .as_bytes(),
    ));
    out.settings_context_id = expected_settings
        .map(|path| checked(path).map(|path| hash(path.as_os_str().as_encoded_bytes())))
        .transpose()?;
    let directory = checked(&store.join(".transactions"))?;
    if !directory.exists() && archived.is_none() {
        return Ok(());
    }
    let _owned_lock = if held_lock.is_none() {
        let lock_path = checked(&store.join(".plugin-store.lock"))?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(lock_path)
            .map_err(|_| "store_lock_unavailable")?;
        lock.try_lock().map_err(|_| "store_busy")?;
        Some(lock)
    } else {
        None
    };
    let index =
        index_revision::capture(&store).map_err(|_| "current_index_snapshot_unavailable")?;
    out.index_revision = Some(hash_json(&index.state)?);
    let index_value = index
        .bytes
        .as_deref()
        .map(serde_json::from_slice::<Value>)
        .transpose()
        .map_err(|_| "current_index_invalid")?;
    let list = || -> Result<Vec<PathBuf>> {
        if let Some(records) = archived {
            if records.len() > MAX_JOURNALS {
                return Err("journal_count_budget_exceeded");
            }
            return Ok(records.keys().map(|name| directory.join(name)).collect());
        }
        let mut paths = Vec::new();
        for (count, entry) in fs::read_dir(&directory)
            .map_err(|_| "journal_directory_unreadable")?
            .enumerate()
        {
            if count >= 256 {
                return Err("journal_directory_scan_budget_exceeded");
            }
            let path = checked(&entry.map_err(|_| "journal_directory_unreadable")?.path())?;
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                paths.push(path);
                if paths.len() > MAX_JOURNALS {
                    return Err("journal_count_budget_exceeded");
                }
            }
        }
        paths.sort();
        Ok(paths)
    };
    let paths = list()?;
    let mut total = 0;
    let mut budget = Budget::default();
    let mut observed = Vec::new();
    for path in &paths {
        let data = journal_bytes(path, MAX_JOURNAL.min(MAX_TOTAL_JOURNALS - total), archived)
            .map_err(|reason| {
                if reason == "metadata_budget_exceeded" {
                    "journal_total_budget_exceeded"
                } else {
                    reason
                }
            })?;
        total += data.len() as u64;
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("invalid_journal_name")?;
        let group = name.starts_with("group-");
        if !group && uuid::Uuid::parse_str(name.trim_end_matches(".json")).is_err() {
            return Err("invalid_journal_name");
        }
        let mut record = RecordPreview {
            journal_id: name.into(),
            journal_sha256: hash(&data),
            kind: if group { "group" } else { "single" }.into(),
            ..Default::default()
        };
        let decoded = if group {
            decode_group(
                &data,
                &store,
                expected_settings,
                &mut budget,
                index_value.as_ref(),
                &mut record,
            )
        } else {
            decode_single(
                &data,
                &store,
                expected_settings,
                &mut budget,
                index_value.as_ref(),
                &mut record,
            )
        };
        if let Err(reason) = &decoded {
            record.reasons.push((*reason).into());
        }
        if let Err(reason) = affected_settings(expected_settings, &mut record) {
            record.reasons.push(reason.into());
        }
        observed.push((
            path.clone(),
            record.journal_sha256.clone(),
            data.len() as u64,
            decoded.unwrap_or_default(),
            record.settings_revisions.clone(),
            record.settings_membership.clone(),
            record.affected_plugins.clone(),
        ));
        out.records.push(record);
    }
    let mut targets = out
        .records
        .iter()
        .flat_map(|r| r.packages.iter())
        .filter(|p| p.slot == "target" || p.slot.ends_with(":target"))
        .filter_map(|p| p.plugin_id.clone())
        .collect::<BTreeSet<_>>();
    targets.extend(
        out.records
            .iter()
            .flat_map(|r| r.enabled_settings.iter().cloned()),
    );
    let dependency_revision =
        dependency_snapshot(&store, index_value.as_ref(), &targets, &mut budget)?;
    out.dependency_revision = Some(dependency_revision.clone());
    if index_revision::capture(&store)
        .map_err(|_| "current_index_snapshot_unavailable")?
        .state
        != index.state
        || list() != Ok(paths)
    {
        return Err("context_changed_during_preview");
    }
    // Recheck exactly the evidence captured above, rather than reopening a legacy
    // record as another schema or claiming a snapshot can authorize future apply.
    for (number, (path, expected, length, package_paths, settings_before, membership, affected)) in
        observed.iter().enumerate()
    {
        if hash(&journal_bytes(path, *length, archived)?) != *expected {
            return Err("journal_changed_during_preview");
        }
        if membership.is_some() {
            let mut fresh = RecordPreview {
                affected_plugins: affected.clone(),
                ..Default::default()
            };
            affected_settings(expected_settings, &mut fresh)?;
            if fresh.settings_revisions != *settings_before
                || fresh.settings_membership != *membership
            {
                return Err("settings_changed_during_preview");
            }
        } else if !settings_before.is_empty() {
            let ids = settings_before.keys().cloned().collect::<Vec<_>>();
            let mut fresh = RecordPreview::default();
            settings(
                expected_settings.ok_or("different_settings_context")?,
                expected_settings,
                &ids,
                &mut fresh,
            )?;
            if fresh.settings_revisions != *settings_before {
                return Err("settings_changed_during_preview");
            }
        }
        for (slot, path) in package_paths.iter().enumerate() {
            let current = capture(path, &mut budget)?;
            let previous = &out.records[number].packages[slot];
            if current.as_ref().map(|v| &v.content_sha256) != previous.content_sha256.as_ref()
                || current.as_ref().and_then(|v| v.receipt_sha256.as_ref())
                    != previous.receipt_sha256.as_ref()
            {
                return Err("package_changed_during_preview");
            }
        }
    }
    if dependency_snapshot(&store, index_value.as_ref(), &targets, &mut budget)?
        != dependency_revision
        || index_revision::capture(&store)
            .map_err(|_| "current_index_snapshot_unavailable")?
            .state
            != index.state
    {
        return Err("dependency_context_changed_during_preview");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn journal_scope_is_checked_before_any_candidate_metadata_read() {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let mut accessed = false;
        let result = child_with_check(&root, &outside.path().join("foreign"), &root, |_| {
            accessed = true;
            Err("should_not_read")
        });
        assert_eq!(result.unwrap_err(), "journal_path_outside_layout");
        assert!(!accessed);
        assert!(
            child_with_check(&root, &root.join("../escape/file"), &root, |_| panic!(
                "traversal reached metadata"
            ))
            .is_err()
        );
        #[cfg(windows)]
        {
            assert!(
                child_with_check(
                    &root,
                    Path::new(r"\\unapproved.invalid\share\file"),
                    &root,
                    |_| panic!("UNC path reached metadata")
                )
                .is_err()
            );
            assert!(
                child_with_check(
                    &root,
                    Path::new(r"\\.\GLOBALROOT\Device\file"),
                    &root,
                    |_| panic!("device path reached metadata")
                )
                .is_err()
            );
            assert!(
                child_with_check(&root, &root.join("NUL.txt"), &root, |_| panic!(
                    "DOS device reached metadata"
                ))
                .is_err()
            );
            assert!(
                child_with_check(&root, &root.join("package:stream"), &root, |_| panic!(
                    "alternate stream reached metadata"
                ))
                .is_err()
            );
            let candidate = root.join("valid");
            let normal = PathBuf::from(
                candidate
                    .to_str()
                    .unwrap()
                    .strip_prefix(r"\\?\")
                    .unwrap_or(candidate.to_str().unwrap()),
            );
            assert_eq!(
                child_with_check(&root, &normal, &root, |_| Ok(candidate.clone())).unwrap(),
                candidate
            );
        }
    }
    #[cfg(windows)]
    #[test]
    fn checked_ancestors_reject_junction_before_inspecting_descendants() {
        let temp = tempfile::tempdir().unwrap();
        let root = checked(temp.path()).unwrap();
        let outside = tempfile::tempdir().unwrap();
        let link = root.join("redirect");
        let result=std::process::Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; $null=New-Item -ItemType Junction -Path $env:POEM_TEST_JUNCTION_LINK -Target $env:POEM_TEST_JUNCTION_TARGET"])
            .env("POEM_TEST_JUNCTION_LINK",&link).env("POEM_TEST_JUNCTION_TARGET",outside.path()).output().unwrap();
        assert!(result.status.success());
        let candidate = link.join("must-not-probe");
        let mut observed = Vec::new();
        let result = check_ancestors(&candidate, |path| {
            observed.push(path.to_path_buf());
            fs::symlink_metadata(path)
        });
        fs::remove_dir(&link).unwrap();
        assert_eq!(result.unwrap_err(), "unsafe_reparse_path");
        assert!(!observed.contains(&candidate));
        assert!(observed.contains(&link));
    }
    #[test]
    fn enabled_setting_references_require_a_real_plugin_without_exporting_values() {
        let temp = tempfile::tempdir().unwrap();
        let store = checked(temp.path()).unwrap();
        let config = store.join("settings.json");
        fs::write(
            &config,
            br#"{"enabledPlugins":{"missing":["PRIVATE_COMPONENT_PATH.md"]}}"#,
        )
        .unwrap();
        let mut report = RecordPreview::default();
        settings(&config, Some(&config), &["missing".into()], &mut report).unwrap();
        assert!(report.enabled_settings.contains("missing"));
        assert!(
            !serde_json::to_string(&report)
                .unwrap()
                .contains("PRIVATE_COMPONENT_PATH")
        );
        let empty_index = serde_json::json!({"plugins":{}});
        assert_eq!(
            dependency_snapshot(
                &store,
                Some(&empty_index),
                &report.enabled_settings,
                &mut Budget::default()
            )
            .unwrap_err(),
            "dependency_graph_not_ready"
        );
        let previous = report.settings_revisions.clone();
        fs::write(&config, br#"{"enabledPlugins":{"missing":false}}"#).unwrap();
        let mut disabled = RecordPreview::default();
        settings(&config, Some(&config), &["missing".into()], &mut disabled).unwrap();
        assert!(disabled.enabled_settings.is_empty());
        assert_ne!(previous, disabled.settings_revisions);
        assert!(
            dependency_snapshot(
                &store,
                Some(&empty_index),
                &disabled.enabled_settings,
                &mut Budget::default()
            )
            .is_ok()
        );
        fs::write(&config, br#"{"enabledPlugins":{"missing":123}}"#).unwrap();
        assert!(
            settings(
                &config,
                Some(&config),
                &["missing".into()],
                &mut RecordPreview::default()
            )
            .is_err()
        );
    }
    #[test]
    fn legacy_preview_binds_dependency_content_and_rejects_broken_graphs() {
        let temp = tempfile::tempdir().unwrap();
        let store = checked(temp.path()).unwrap();
        let consumer = store.join("consumer");
        let provider = store.join("provider");
        fs::create_dir(&consumer).unwrap();
        fs::create_dir(&provider).unwrap();
        let consumer_manifest = serde_json::json!({"name":"consumer","version":"1.0.0","dependencies":[{"name":"provider","version":"^1.0.0"}]});
        fs::write(
            consumer.join("plugin.json"),
            serde_json::to_vec(&consumer_manifest).unwrap(),
        )
        .unwrap();
        fs::write(
            provider.join("plugin.json"),
            br#"{"name":"provider","version":"1.0.0"}"#,
        )
        .unwrap();
        let mut index = serde_json::json!({"plugins":{"consumer":[{"installPath":consumer,"version":"1.0.0"}]}});
        let targets = BTreeSet::from(["consumer".to_string()]);
        assert_eq!(
            dependency_snapshot(&store, Some(&index), &targets, &mut Budget::default())
                .unwrap_err(),
            "dependency_graph_not_ready"
        );
        index["plugins"]["provider"] =
            serde_json::json!([{"installPath":provider,"version":"1.0.0"}]);
        let before =
            dependency_snapshot(&store, Some(&index), &targets, &mut Budget::default()).unwrap();
        fs::write(provider.join("data.txt"), "provider data changed").unwrap();
        assert_ne!(
            dependency_snapshot(&store, Some(&index), &targets, &mut Budget::default()).unwrap(),
            before
        );
        fs::create_dir(store.join(".transactions")).unwrap();
        File::create(store.join(".plugin-store.lock")).unwrap();
        fs::write(
            store.join("installed_plugins.json"),
            serde_json::to_vec(&index).unwrap(),
        )
        .unwrap();
        let fingerprint = capture(&consumer, &mut Budget::default())
            .unwrap()
            .unwrap()
            .content_sha256;
        let journal = store
            .join(".transactions")
            .join(format!("{}.json", uuid::Uuid::new_v4()));
        let config = store.join("settings.json");
        let components = serde_json::json!(["PRIVATE_COMPONENT_PATH/commands/help.md"]);
        fs::write(
            &config,
            serde_json::to_vec(&serde_json::json!({"enabledPlugins":{"consumer":components}}))
                .unwrap(),
        )
        .unwrap();
        let record = serde_json::json!({"version":3,"target":consumer,"staging":store.join(".install-consumer"),"recovery":store.join(".trash/legacy-original"),"old_fingerprint":fingerprint,"new_fingerprint":null,"config":{"path":config,"id":"consumer","before":{"value":components,"token":"initial"},"writes":[]},"index":null,"index_digest":null});
        let raw = serde_json::to_vec(&record).unwrap();
        fs::write(&journal, &raw).unwrap();
        let report = preview_at(&store, &store, Some(&config));
        assert!(report.current_state_consistent, "{report:?}");
        assert!(report.dependency_revision.is_some());
        assert!(!report.apply_available);
        assert!(
            !serde_json::to_string(&report)
                .unwrap()
                .contains("PRIVATE_COMPONENT_PATH")
        );
        assert_eq!(fs::read(&journal).unwrap(), raw);
        fs::write(
            provider.join("plugin.json"),
            br#"{"name":"provider","version":"2.0.0"}"#,
        )
        .unwrap();
        index["plugins"]["provider"][0]["version"] = serde_json::json!("2.0.0");
        assert_eq!(
            dependency_snapshot(&store, Some(&index), &targets, &mut Budget::default())
                .unwrap_err(),
            "dependency_graph_not_ready"
        );
        fs::write(
            provider.join("plugin.json"),
            br#"{"name":"provider","version":"1.0.0","dependencies":["consumer"]}"#,
        )
        .unwrap();
        index["plugins"]["provider"][0]["version"] = serde_json::json!("1.0.0");
        assert_eq!(
            dependency_snapshot(&store, Some(&index), &targets, &mut Budget::default())
                .unwrap_err(),
            "dependency_graph_not_ready"
        );
    }
    #[test]
    fn preview_package_budget_refuses_before_touching_the_path() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("absent");
        let mut budget = Budget {
            packages: MAX_PACKAGES,
            ..Default::default()
        };
        assert!(matches!(
            package(&missing, "target", &mut budget),
            Err("package_count_budget_exceeded")
        ));
        assert!(!missing.exists());
    }
    #[test]
    fn preview_rejects_missing_or_ambiguous_current_index_identity() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(
            temp.path().join("plugin.json"),
            br#"{"name":"demo","version":"1.0.0"}"#,
        )
        .unwrap();
        let plugin = poem_plugins::PluginDiscovery::discover_plugin_dir(temp.path()).unwrap();
        let target = checked(temp.path()).unwrap();
        assert!(
            index_consistent(None, &plugin, &target).is_ok(),
            "directory discovery does not require creating an index"
        );
        assert!(
            index_consistent(Some(&serde_json::json!({"plugins":{}})), &plugin, &target).is_err()
        );
        let entry = serde_json::json!({"installPath":target,"version":"1.0.0"});
        assert!(
            index_consistent(
                Some(&serde_json::json!({"plugins":{"demo":[entry.clone()]}})),
                &plugin,
                &target
            )
            .is_ok()
        );
        assert!(
            index_consistent(
                Some(&serde_json::json!({"plugins":{"demo":[entry.clone(),entry]}})),
                &plugin,
                &target
            )
            .is_err()
        );
    }
    #[test]
    fn unknown_schema_is_refused_and_raw_settings_or_paths_are_not_exported() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("store");
        fs::create_dir_all(store.join(".transactions")).unwrap();
        File::create(store.join(".plugin-store.lock")).unwrap();
        let journal = store
            .join(".transactions")
            .join(format!("{}.json", uuid::Uuid::new_v4()));
        let raw = br#"{"version":999,"secret":"DO_NOT_EXPORT","path":"D:/private"}"#;
        fs::write(&journal, raw).unwrap();
        let report = preview_at(&store, temp.path(), None);
        assert!(!report.apply_available);
        assert!(!report.current_state_consistent);
        assert!(!report.records[0].reasons.is_empty());
        let encoded = serde_json::to_string(&report).unwrap();
        assert!(!encoded.contains("DO_NOT_EXPORT"));
        assert!(!encoded.contains("D:/private"));
        assert_eq!(fs::read(journal).unwrap(), raw);
    }
    #[test]
    fn missing_store_preview_does_not_allocate() {
        let temp = tempfile::tempdir().unwrap();
        let store = temp.path().join("missing");
        let report = preview_at(&store, temp.path(), None);
        assert!(!report.apply_available);
        assert!(!store.exists());
    }
}
