//! Per-plugin settings file shared between the host (written from the plugin's own page) and the
//! plugin's MCP process (read at start-up from `${PLUGIN_DATA}/settings.json`).
//!
//! The file lives in the plugin data directory, which is not reachable through the model-facing
//! tool surface: only the plugin page bridge (`pluginSettings.*`, scope `host.plugin.settings`)
//! writes it, so the model cannot change a plugin's own safety switches through a tool call.
//!
//! Lifecycle:
//! - the file carries a `_schema` number so a newer plugin can migrate an older file;
//! - uninstalling can **keep** the data (a reinstall finds it again, because the directory is
//!   named after the plugin id) or **purge** it;
//! - when data is kept, a reinstall must not silently restore anything that widens what the
//!   plugin may do: see [`SAFE_RESET_KEYS`].

use crate::portable_mcp::portable_data_directory;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub const SETTINGS_FILE: &str = "settings.json";
/// Reserved key holding the file's schema number. Not writable through `pluginSettings.write`.
pub const SCHEMA_KEY: &str = "_schema";

/// Keys a reinstall resets to "off" even when the old data is kept. They enable or widen
/// capabilities, so a kept file must never turn them back on by itself. Preferences that only
/// choose between equally safe options (for example an isolation mode) are kept.
pub const SAFE_RESET_KEYS: &[&str] = &["enabled", "allowDesktopScope", CHAT_MODE_KEY];
/// Setting holding how the plugin takes part in ordinary chat: `off` (default), `observe`, `takeover`.
pub const CHAT_MODE_KEY: &str = "chatMode";

/// What to do with a plugin's data when the plugin is removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataDisposition {
    /// Leave the data where it is; a reinstall finds it again.
    Keep,
    /// Delete the data directory. Not recoverable.
    Purge,
}

/// Path of the data directory (what the plugin process sees as `PLUGIN_DATA`).
pub fn data_dir(plugin_id: &str) -> PathBuf {
    portable_data_directory(plugin_id)
}

/// Path of the settings file for `plugin_id`.
pub fn settings_path(plugin_id: &str) -> PathBuf {
    data_dir(plugin_id).join(SETTINGS_FILE)
}

/// Reads the settings object; a missing file is an empty object, a corrupt file is an error.
pub fn read_at(path: &Path) -> Result<Map<String, Value>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => Ok(Map::new()),
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => Ok(map),
            Ok(_) => Err(format!("{} is not a JSON object", path.display())),
            Err(error) => Err(format!("{}: {error}", path.display())),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(format!("{}: {error}", path.display())),
    }
}

/// Merges `values` into the file atomically and returns the resulting object.
///
/// The reserved schema key cannot be written through this path.
pub fn write_at(path: &Path, values: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    if values.contains_key(SCHEMA_KEY) {
        return Err(format!("{SCHEMA_KEY} is reserved"));
    }
    let mut current = read_at(path)?;
    for (key, value) in values {
        current.insert(key.clone(), value.clone());
    }
    store_at(path, &current)?;
    Ok(current)
}

fn store_at(path: &Path, object: &Map<String, Value>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(&Value::Object(object.clone()))
        .map_err(|error| error.to_string())?;
    poem_config::private_file::write_atomic(path, &bytes).map_err(|error| error.to_string())
}

/// The values a plugin page may see: everything except the reserved internal keys.
pub fn public_values(all: &Map<String, Value>) -> Map<String, Value> {
    all.iter()
        .filter(|(key, _)| key.as_str() != SCHEMA_KEY)
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// Reads the calling plugin's settings as the page may see them.
pub fn read(plugin_id: &str) -> Result<Map<String, Value>, String> {
    read_at(&settings_path(plugin_id)).map(|all| public_values(&all))
}

/// Merges `values` and returns what the page may see afterwards.
pub fn write(plugin_id: &str, values: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    write_at(&settings_path(plugin_id), values).map(|all| public_values(&all))
}

/// Keys only the host UI may set. A plugin page (`pluginSettings.write`) must not be able to switch
/// on its own chat access, so this is the path for plugin-originated writes.
pub const HOST_ONLY_KEYS: &[&str] = &[CHAT_MODE_KEY, "slotRequest", "handledRequest"];

/// Like [`write`], for writes that come from the plugin itself: refuses the host-only keys.
pub fn write_from_plugin(
    plugin_id: &str,
    values: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    if let Some(key) = values
        .keys()
        .find(|key| HOST_ONLY_KEYS.contains(&key.as_str()))
    {
        return Err(format!(
            "{key} can only be changed by the user in Poem's plugin settings"
        ));
    }
    write(plugin_id, values)
}

// ------------------------------------------------------------------------------------------
// Removal and reinstall
// ------------------------------------------------------------------------------------------

/// Outcome of [`apply_disposition_at`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DispositionReport {
    pub disposition: DataDisposition,
    /// The data directory existed before the call.
    pub had_data: bool,
    /// Bytes freed (purge only).
    pub bytes_removed: u64,
}

fn dir_size(path: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => dir_size(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

/// Applies the user's choice to the data directory `dir`.
///
/// Purge refuses anything that is not a plain directory (a symlink or a file), so a crafted
/// layout cannot make removal delete something outside the plugin's own data.
pub fn apply_disposition_at(
    dir: &Path,
    disposition: DataDisposition,
) -> Result<DispositionReport, String> {
    let meta = match std::fs::symlink_metadata(dir) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("{}: {error}", dir.display())),
    };
    let had_data = meta.is_some();
    let mut bytes_removed = 0;
    if disposition == DataDisposition::Purge {
        if let Some(meta) = &meta {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(format!(
                    "{} is not a plain directory; refusing to delete it",
                    dir.display()
                ));
            }
            bytes_removed = dir_size(dir);
            std::fs::remove_dir_all(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
        }
    }
    Ok(DispositionReport {
        disposition,
        had_data,
        bytes_removed,
    })
}

pub fn apply_disposition(
    plugin_id: &str,
    disposition: DataDisposition,
) -> Result<DispositionReport, String> {
    apply_disposition_at(&data_dir(plugin_id), disposition)
}

/// What a reinstall found in an existing data directory.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReinstallScan {
    /// A data directory with at least one entry exists.
    pub has_data: bool,
    /// The settings file exists and parses.
    pub has_settings: bool,
    /// Keys from [`SAFE_RESET_KEYS`] that were on and have now been switched off.
    pub reset_keys: Vec<String>,
    /// The settings file could not be read; it is left untouched for the user to inspect.
    pub unreadable: Option<String>,
}

/// Called when a plugin is installed. If an earlier installation left data behind, the settings
/// are reused except that [`SAFE_RESET_KEYS`] are forced off, so a reinstall never re-enables a
/// capability the user did not enable again.
///
/// A corrupt settings file is reported, not overwritten.
pub fn prepare_reinstall_at(dir: &Path) -> ReinstallScan {
    let mut scan = ReinstallScan::default();
    scan.has_data = std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some());
    if !scan.has_data {
        return scan;
    }
    let path = dir.join(SETTINGS_FILE);
    if !path.exists() {
        return scan;
    }
    let mut settings = match read_at(&path) {
        Ok(settings) => settings,
        Err(error) => {
            scan.unreadable = Some(error);
            return scan;
        }
    };
    scan.has_settings = true;
    for key in SAFE_RESET_KEYS {
        // `chatMode` is a string switch whose "off" is the text "off"; the others are booleans.
        let off = if *key == CHAT_MODE_KEY {
            Value::String("off".into())
        } else {
            Value::Bool(false)
        };
        if settings.get(*key).is_some_and(|value| value != &off) {
            settings.insert((*key).to_string(), off);
            scan.reset_keys.push((*key).to_string());
        }
    }
    if !scan.reset_keys.is_empty() {
        if let Err(error) = store_at(&path, &settings) {
            scan.unreadable = Some(error);
        }
    }
    scan
}

pub fn prepare_reinstall(plugin_id: &str) -> ReinstallScan {
    prepare_reinstall_at(&data_dir(plugin_id))
}

// ------------------------------------------------------------------------------------------
// Schema migration
// ------------------------------------------------------------------------------------------

/// One migration step: rewrites a settings object from `from` to `from + 1`.
pub type Migration = fn(&mut Map<String, Value>);

/// Result of [`migrate_at`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationOutcome {
    /// Already at the target version, or no file.
    Unchanged,
    /// Migrated from `from` to `to`; the previous file was saved as `settings.json.v<from>.bak`.
    Migrated { from: u32, to: u32 },
    /// The file was written by a newer plugin than this one; it was not modified.
    TooNew { found: u32, supported: u32 },
}

/// Migrates the settings file at `path` to schema `target` using `steps` (`steps[n]` upgrades
/// version `n` to `n + 1`). A missing `_schema` means version 0.
///
/// Before any change the old file is copied to `settings.json.v<from>.bak` so a bad migration can
/// be undone. A file from a newer plugin is never rewritten (a downgrade would otherwise lose or
/// mis-read newer keys).
pub fn migrate_at(
    path: &Path,
    target: u32,
    steps: &[Migration],
) -> Result<MigrationOutcome, String> {
    if !path.exists() {
        return Ok(MigrationOutcome::Unchanged);
    }
    let mut settings = read_at(path)?;
    let found = match settings.get(SCHEMA_KEY) {
        None => 0,
        Some(value) => value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| format!("{SCHEMA_KEY} must be a non-negative integer"))?,
    };
    if found > target {
        return Ok(MigrationOutcome::TooNew {
            found,
            supported: target,
        });
    }
    if found == target && settings.contains_key(SCHEMA_KEY) {
        return Ok(MigrationOutcome::Unchanged);
    }
    // Every version from `found` up to `target` needs a step; check before touching anything.
    if (found..target).any(|version| steps.get(version as usize).is_none()) {
        return Err(format!("no migration path from schema {found} to {target}"));
    }
    let backup = path.with_extension(format!("json.v{found}.bak"));
    std::fs::copy(path, &backup).map_err(|error| format!("{}: {error}", backup.display()))?;
    for version in found..target {
        let step = steps
            .get(version as usize)
            .ok_or_else(|| format!("missing migration step {version} -> {}", version + 1))?;
        step(&mut settings);
    }
    settings.insert(SCHEMA_KEY.to_string(), Value::from(target));
    store_at(path, &settings)?;
    Ok(MigrationOutcome::Migrated {
        from: found,
        to: target,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn missing_file_is_empty_and_writes_merge() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join(SETTINGS_FILE);
        assert!(read_at(&path).unwrap().is_empty());
        write_at(&path, &object(json!({"enabled": true}))).unwrap();
        let merged = write_at(&path, &object(json!({"isolation": "window"}))).unwrap();
        assert_eq!(merged["enabled"], json!(true));
        assert_eq!(merged["isolation"], json!("window"));
        assert_eq!(read_at(&path).unwrap(), merged);
    }

    #[test]
    fn corrupt_file_is_reported_not_silently_reset_on_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, "[1,2]").unwrap();
        assert!(read_at(&path).is_err());
    }

    #[test]
    fn writes_refuse_to_replace_a_corrupt_settings_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        let original = b"{not-json";
        std::fs::write(&path, original).unwrap();
        assert!(write_at(&path, &object(json!({"enabled": true}))).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn the_schema_key_cannot_be_written_through_the_plugin_bridge() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        assert!(write_at(&path, &object(json!({"_schema": 99}))).is_err());
        assert!(!path.exists());
    }

    // ---- purge / keep

    #[test]
    fn keep_leaves_everything_and_purge_deletes_everything() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join(SETTINGS_FILE), "{}").unwrap();
        std::fs::write(dir.join("sub").join("audit.jsonl"), "x".repeat(100)).unwrap();

        let kept = apply_disposition_at(&dir, DataDisposition::Keep).unwrap();
        assert!(kept.had_data && kept.bytes_removed == 0);
        assert!(dir.join(SETTINGS_FILE).exists());

        let purged = apply_disposition_at(&dir, DataDisposition::Purge).unwrap();
        assert!(purged.had_data);
        assert_eq!(purged.bytes_removed, 102);
        assert!(!dir.exists());
    }

    #[test]
    fn purge_and_keep_are_fine_when_there_is_no_data() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("never-existed");
        for disposition in [DataDisposition::Keep, DataDisposition::Purge] {
            let report = apply_disposition_at(&dir, disposition).unwrap();
            assert!(!report.had_data);
        }
    }

    #[test]
    fn purge_refuses_a_plain_file_in_place_of_the_directory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("data");
        std::fs::write(&path, "not a directory").unwrap();
        assert!(apply_disposition_at(&path, DataDisposition::Purge).is_err());
        assert!(path.exists(), "the file must survive");
    }

    #[cfg(unix)]
    #[test]
    fn purge_refuses_a_symlink_and_never_touches_its_target() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("precious");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep.txt"), "keep").unwrap();
        let link = root.path().join("data");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(apply_disposition_at(&link, DataDisposition::Purge).is_err());
        assert!(target.join("keep.txt").exists());
    }

    // ---- reinstall

    #[test]
    fn reinstall_without_data_finds_nothing() {
        let root = tempfile::tempdir().unwrap();
        let scan = prepare_reinstall_at(&root.path().join("data"));
        assert_eq!(scan, ReinstallScan::default());
        std::fs::create_dir_all(root.path().join("empty")).unwrap();
        assert!(!prepare_reinstall_at(&root.path().join("empty")).has_data);
    }

    #[test]
    fn reinstall_keeps_preferences_but_forces_risky_switches_off() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        let path = dir.join(SETTINGS_FILE);
        write_at(
            &path,
            &object(json!({"enabled": true, "allowDesktopScope": true, "isolation": "window"})),
        )
        .unwrap();

        let scan = prepare_reinstall_at(&dir);
        assert!(scan.has_data && scan.has_settings && scan.unreadable.is_none());
        assert_eq!(
            scan.reset_keys,
            vec!["enabled".to_string(), "allowDesktopScope".to_string()]
        );

        let after = read_at(&path).unwrap();
        assert_eq!(after["enabled"], json!(false));
        assert_eq!(after["allowDesktopScope"], json!(false));
        assert_eq!(
            after["isolation"],
            json!("window"),
            "a safe preference is kept"
        );
    }

    #[test]
    fn a_plugin_cannot_switch_on_its_own_chat_mode() {
        let values = object(json!({"chatMode": "takeover"}));
        assert!(write_from_plugin("x", &values).is_err());
        assert!(write_from_plugin("x", &object(json!({"slotRequest": {}}))).is_err());
        assert!(HOST_ONLY_KEYS.contains(&CHAT_MODE_KEY));
    }

    #[test]
    fn reinstall_turns_the_chat_mode_back_to_off() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        let path = dir.join(SETTINGS_FILE);
        write_at(&path, &object(json!({"chatMode": "takeover"}))).unwrap();
        assert_eq!(
            prepare_reinstall_at(&dir).reset_keys,
            vec![CHAT_MODE_KEY.to_string()]
        );
        assert_eq!(read_at(&path).unwrap()[CHAT_MODE_KEY], json!("off"));
        // Already off: nothing to report.
        assert!(prepare_reinstall_at(&dir).reset_keys.is_empty());
    }

    #[test]
    fn reinstall_leaves_already_off_switches_and_reports_nothing_to_reset() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        write_at(
            &dir.join(SETTINGS_FILE),
            &object(json!({"enabled": false, "isolation": "window"})),
        )
        .unwrap();
        let scan = prepare_reinstall_at(&dir);
        assert!(scan.has_settings && scan.reset_keys.is_empty());
    }

    #[test]
    fn a_non_boolean_risky_value_is_also_reset() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        write_at(&dir.join(SETTINGS_FILE), &object(json!({"enabled": "yes"}))).unwrap();
        let scan = prepare_reinstall_at(&dir);
        assert_eq!(scan.reset_keys, vec!["enabled".to_string()]);
        assert_eq!(
            read_at(&dir.join(SETTINGS_FILE)).unwrap()["enabled"],
            json!(false)
        );
    }

    #[test]
    fn reinstall_does_not_overwrite_a_corrupt_file() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(SETTINGS_FILE), "{oops").unwrap();
        let scan = prepare_reinstall_at(&dir);
        assert!(scan.unreadable.is_some() && !scan.has_settings);
        assert_eq!(
            std::fs::read_to_string(dir.join(SETTINGS_FILE)).unwrap(),
            "{oops"
        );
    }

    #[test]
    fn reinstall_with_data_but_no_settings_file_is_reported_as_data_only() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("audit.jsonl"), "{}").unwrap();
        let scan = prepare_reinstall_at(&dir);
        assert!(scan.has_data && !scan.has_settings);
    }

    // ---- migration

    fn v0_to_v1(settings: &mut Map<String, Value>) {
        // schema 0 stored `allow_desktop` ; schema 1 calls it `allowDesktopScope`
        if let Some(value) = settings.remove("allow_desktop") {
            settings.insert("allowDesktopScope".into(), value);
        }
    }
    fn v1_to_v2(settings: &mut Map<String, Value>) {
        settings
            .entry("isolation")
            .or_insert(json!("hidden-desktop"));
    }

    #[test]
    fn migration_runs_every_step_in_order_and_keeps_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"enabled":true,"allow_desktop":true}"#).unwrap();

        let outcome = migrate_at(&path, 2, &[v0_to_v1, v1_to_v2]).unwrap();
        assert_eq!(outcome, MigrationOutcome::Migrated { from: 0, to: 2 });

        let after = read_at(&path).unwrap();
        assert_eq!(after["allowDesktopScope"], json!(true));
        assert!(!after.contains_key("allow_desktop"));
        assert_eq!(after["isolation"], json!("hidden-desktop"));
        assert_eq!(after[SCHEMA_KEY], json!(2));

        let backup = std::fs::read_to_string(dir.path().join("settings.json.v0.bak")).unwrap();
        assert!(
            backup.contains("allow_desktop"),
            "the backup is the file as it was"
        );
    }

    #[test]
    fn migration_is_a_no_op_at_the_target_version_and_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"_schema":2,"enabled":true}"#).unwrap();
        assert_eq!(
            migrate_at(&path, 2, &[v0_to_v1, v1_to_v2]).unwrap(),
            MigrationOutcome::Unchanged
        );
        assert!(!dir.path().join("settings.json.v2.bak").exists());

        std::fs::write(&path, r#"{"enabled":true}"#).unwrap();
        migrate_at(&path, 2, &[v0_to_v1, v1_to_v2]).unwrap();
        assert_eq!(
            migrate_at(&path, 2, &[v0_to_v1, v1_to_v2]).unwrap(),
            MigrationOutcome::Unchanged
        );
    }

    #[test]
    fn a_file_from_a_newer_plugin_is_not_rewritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        let text = r#"{"_schema":5,"futureKey":1}"#;
        std::fs::write(&path, text).unwrap();
        assert_eq!(
            migrate_at(&path, 2, &[v0_to_v1, v1_to_v2]).unwrap(),
            MigrationOutcome::TooNew {
                found: 5,
                supported: 2
            }
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn migration_reports_a_missing_step_instead_of_guessing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"enabled":true}"#).unwrap();
        assert!(migrate_at(&path, 3, &[v0_to_v1]).is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            r#"{"enabled":true}"#,
            "file untouched on failure"
        );
    }

    #[test]
    fn an_invalid_schema_value_is_an_error_not_a_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"_schema":"two"}"#).unwrap();
        assert!(migrate_at(&path, 2, &[v0_to_v1, v1_to_v2]).is_err());
    }

    #[test]
    fn migrating_a_missing_file_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        assert_eq!(
            migrate_at(&path, 2, &[v0_to_v1, v1_to_v2]).unwrap(),
            MigrationOutcome::Unchanged
        );
        assert!(!path.exists());
    }

    // ---- host-only keys and reinstall edge cases

    /// Points the plugin cache (and so every plugin data dir) at a temp dir for one test.
    struct CacheDirGuard {
        old: Option<String>,
    }

    static CACHE_DIR_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    impl CacheDirGuard {
        fn set(dir: &Path) -> Self {
            let old = std::env::var("POEM_CODE_PLUGIN_CACHE_DIR").ok();
            unsafe {
                std::env::set_var("POEM_CODE_PLUGIN_CACHE_DIR", dir);
            }
            Self { old }
        }
    }

    impl Drop for CacheDirGuard {
        fn drop(&mut self) {
            unsafe {
                match self.old.as_ref() {
                    Some(value) => std::env::set_var("POEM_CODE_PLUGIN_CACHE_DIR", value),
                    None => std::env::remove_var("POEM_CODE_PLUGIN_CACHE_DIR"),
                }
            }
        }
    }

    #[test]
    fn write_from_plugin_refuses_every_host_only_key_and_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let _lock = CACHE_DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cache = CacheDirGuard::set(root.path());
        let plugin = "host-only-keys-test";
        for key in HOST_ONLY_KEYS {
            let values = object(json!({ *key: "anything" }));
            let error = write_from_plugin(plugin, &values).expect_err(key);
            assert!(error.contains(key), "{error}");
        }
        assert!(
            !settings_path(plugin).exists(),
            "a refused write must not create the file"
        );
    }

    #[test]
    fn write_from_plugin_refuses_host_only_keys_mixed_with_normal_ones() {
        let root = tempfile::tempdir().unwrap();
        let _lock = CACHE_DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cache = CacheDirGuard::set(root.path());
        let plugin = "host-only-mixed-test";
        let values = object(json!({"isolation": "window", "chatMode": "observe"}));
        assert!(write_from_plugin(plugin, &values).is_err());
        assert!(
            !settings_path(plugin).exists(),
            "the normal key must not sneak in"
        );
    }

    #[test]
    fn write_from_plugin_accepts_a_normal_key() {
        let root = tempfile::tempdir().unwrap();
        let _lock = CACHE_DIR_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _cache = CacheDirGuard::set(root.path());
        let plugin = "normal-key-test";
        let merged = write_from_plugin(plugin, &object(json!({"isolation": "window"}))).unwrap();
        assert_eq!(merged["isolation"], json!("window"));
        assert_eq!(
            read_at(&settings_path(plugin)).unwrap()["isolation"],
            json!("window")
        );
    }

    #[test]
    fn reinstall_resets_every_non_off_chat_mode_value_to_off() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        let path = dir.join(SETTINGS_FILE);
        for value in [json!("observe"), json!("takeover"), json!(true), json!(42)] {
            write_at(&path, &object(json!({ CHAT_MODE_KEY: value.clone() }))).unwrap();
            let scan = prepare_reinstall_at(&dir);
            assert_eq!(scan.reset_keys, vec![CHAT_MODE_KEY.to_string()], "{value}");
            assert!(scan.unreadable.is_none(), "{value}");
            assert_eq!(
                read_at(&path).unwrap()[CHAT_MODE_KEY],
                json!("off"),
                "{value}"
            );
        }
    }

    #[test]
    fn reinstall_leaves_an_off_chat_mode_untouched() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        let path = dir.join(SETTINGS_FILE);
        write_at(
            &path,
            &object(json!({ CHAT_MODE_KEY: "off", "isolation": "window" })),
        )
        .unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        let scan = prepare_reinstall_at(&dir);
        assert!(scan.reset_keys.is_empty());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            before,
            "no rewrite when nothing changed"
        );
    }
}

#[cfg(test)]
mod bridge_tests {
    use super::*;
    use serde_json::json;

    /// The plugin page edits settings through `write_at`; a file that carries a schema number
    /// must keep it, or a later migration would re-run on an already migrated file.
    #[test]
    fn a_page_write_keeps_the_schema_number_the_plugin_stored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"_schema":1,"enabled":false}"#).unwrap();
        let merged = write_at(&path, json!({"enabled": true}).as_object().unwrap()).unwrap();
        assert_eq!(merged[SCHEMA_KEY], json!(1));
        assert_eq!(merged["enabled"], json!(true));
    }

    #[test]
    fn page_visible_values_never_include_the_schema_key() {
        let mut all = serde_json::Map::new();
        all.insert(SCHEMA_KEY.into(), json!(1));
        all.insert("enabled".into(), json!(true));
        let visible = public_values(&all);
        assert!(!visible.contains_key(SCHEMA_KEY));
        assert_eq!(visible["enabled"], json!(true));
    }
}
