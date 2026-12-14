//! Plugin settings: `${PLUGIN_DATA}/settings.json`.
//!
//! The file is written by the host when the plugin's own settings page calls
//! `PoemHost.pluginSettings.write` (scope `host.plugin.settings`). It is not reachable through any
//! MCP tool this plugin exposes, so the model cannot loosen its own safety switches.
//!
//! The server reads it once at start-up and turns it into the `POEMAI_COMPUTER_USE_*` environment
//! the backends already understand. Invalid or missing values fall back to the safe defaults
//! (disabled, hidden desktop, no desktop scope). Changes take effect on the next server start.

use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub const SETTINGS_FILE: &str = "settings.json";

/// Reserved key holding the file's schema number (written by the plugin, never by the page).
pub const SCHEMA_KEY: &str = "_schema";
/// Schema this build understands. Bump it and append a step to [`MIGRATIONS`] to change the file.
pub const CURRENT_SCHEMA: u32 = 1;

/// `MIGRATIONS[n]` rewrites schema `n` into `n + 1`. A file without `_schema` is schema 0.
pub const MIGRATIONS: &[fn(&mut Map<String, Value>)] = &[migrate_0_to_1];

/// Schema 0 -> 1: the earliest files used snake_case keys. Moves them to the current names; an
/// existing current-name key wins over a stale one.
fn migrate_0_to_1(settings: &mut Map<String, Value>) {
    for (old, new) in [("allow_desktop_scope", "allowDesktopScope")] {
        if let Some(value) = settings.remove(old) {
            settings.entry(new.to_string()).or_insert(value);
        }
    }
}

pub const ISOLATION_HIDDEN_DESKTOP: &str = "hidden-desktop";
pub const ISOLATION_WINDOW: &str = "window";

pub const SCREENSHOT_BOTH: &str = "both";
pub const SCREENSHOT_IMAGE: &str = "image";
pub const SCREENSHOT_TEXT: &str = "text";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputerUseSettings {
    pub enabled: bool,
    pub allow_desktop_scope: bool,
    pub isolation: String,
    /// What `screenshot` returns: `both` (default), `image`, or `text` for APIs without image support.
    pub screenshot_mode: String,
}

impl Default for ComputerUseSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            allow_desktop_scope: false,
            isolation: ISOLATION_HIDDEN_DESKTOP.to_string(),
            screenshot_mode: SCREENSHOT_BOTH.to_string(),
        }
    }
}

impl ComputerUseSettings {
    /// Reads from a settings object. Wrong types or unknown isolation values use the defaults.
    pub fn from_object(values: &Map<String, Value>) -> Self {
        let defaults = Self::default();
        let flag = |key: &str, fallback: bool| match values.get(key) {
            Some(Value::Bool(value)) => *value,
            _ => fallback,
        };
        let isolation = match values.get("isolation").and_then(Value::as_str) {
            Some(value @ (ISOLATION_HIDDEN_DESKTOP | ISOLATION_WINDOW)) => value.to_string(),
            _ => defaults.isolation.clone(),
        };
        let screenshot_mode = match values.get("screenshotMode").and_then(Value::as_str) {
            Some(value @ (SCREENSHOT_BOTH | SCREENSHOT_IMAGE | SCREENSHOT_TEXT)) => value.to_string(),
            _ => defaults.screenshot_mode.clone(),
        };
        Self {
            screenshot_mode,
            enabled: flag("enabled", defaults.enabled),
            allow_desktop_scope: flag("allowDesktopScope", defaults.allow_desktop_scope),
            isolation,
        }
    }

    /// Environment the backends read. Isolation and desktop scope come only from the settings
    /// file, never from the parent environment.
    pub fn backend_env(&self) -> Vec<(&'static str, String)> {
        let mut env = vec![(crate::computer_use::COMPUTER_USE_ISOLATION_ENV, self.isolation.clone())];
        if self.allow_desktop_scope {
            env.push((crate::computer_use::COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV, "1".to_string()));
        }
        env.push((
            crate::computer_use::COMPUTER_USE_SCREENSHOT_MODE_ENV,
            self.screenshot_mode.clone(),
        ));
        if crate::computer_use::virtual_screen_enabled(&self.isolation, None) {
            env.push((crate::computer_use::COMPUTER_USE_VIRTUAL_SCREEN_ENV, "1".to_string()));
        }
        env
    }
}

/// `${PLUGIN_DATA}/settings.json`, or `None` when the host did not provide a data directory.
pub fn settings_path() -> Option<PathBuf> {
    std::env::var_os("PLUGIN_DATA").map(|dir| Path::new(&dir).join(SETTINGS_FILE))
}

/// Writes `enabled: false` into the settings file, keeping every other key. Used by the emergency
/// stop, so it never invents a file: a missing or corrupt file is left alone and the live gate
/// already treats those as off. Returns whether the switch is now off on disk.
pub fn switch_off(path: &Path) -> bool {
    let mut map = match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => return true,
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => map,
            _ => return false,
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(_) => return false,
    };
    if map.get("enabled") == Some(&Value::Bool(false)) {
        return true;
    }
    map.insert("enabled".to_string(), Value::Bool(false));
    let Ok(bytes) = serde_json::to_vec_pretty(&Value::Object(map)) else {
        return false;
    };
    let tmp = path.with_extension("json.stop.tmp");
    if std::fs::write(&tmp, bytes).is_err() {
        return false;
    }
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    true
}

/// Loads the settings; a missing file means defaults, an unreadable or corrupt one is an error.
///
/// The file's schema is checked first:
/// - older (or no `_schema`): migrated in memory by [`MIGRATIONS`];
/// - newer than [`CURRENT_SCHEMA`]: **refused**. A downgraded plugin must not guess what newer
///   keys mean, and silently ignoring them could leave a safety switch in the wrong state.
pub fn load(path: &Path) -> Result<ComputerUseSettings, String> {
    let map = match std::fs::read_to_string(path) {
        Ok(text) if text.trim().is_empty() => return Ok(ComputerUseSettings::default()),
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(map)) => map,
            Ok(_) => return Err(format!("{} is not a JSON object", path.display())),
            Err(error) => return Err(format!("{}: {error}", path.display())),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ComputerUseSettings::default());
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    Ok(ComputerUseSettings::from_object(&upgrade(map, path)?))
}

/// Brings a parsed settings object to [`CURRENT_SCHEMA`] in memory.
fn upgrade(mut map: Map<String, Value>, path: &Path) -> Result<Map<String, Value>, String> {
    let found = match map.get(SCHEMA_KEY) {
        None => 0,
        Some(value) => value
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| format!("{}: {SCHEMA_KEY} must be a non-negative integer", path.display()))?,
    };
    if found > CURRENT_SCHEMA {
        return Err(format!(
            "{}: settings were written by a newer Computer Use plugin (schema {found}, this version supports {CURRENT_SCHEMA}); update the plugin or delete the file",
            path.display()
        ));
    }
    for version in found..CURRENT_SCHEMA {
        MIGRATIONS[version as usize](&mut map);
    }
    Ok(map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn defaults_are_the_safe_ones() {
        let settings = ComputerUseSettings::default();
        assert!(!settings.enabled);
        assert!(!settings.allow_desktop_scope);
        assert_eq!(settings.isolation, "hidden-desktop");
    }

    #[test]
    fn screenshot_mode_defaults_to_both_and_accepts_only_known_values() {
        assert_eq!(ComputerUseSettings::default().screenshot_mode, "both");
        for (raw, expected) in [("text", "text"), ("image", "image"), ("both", "both"), ("png", "both")] {
            let settings = ComputerUseSettings::from_object(&object(json!({ "screenshotMode": raw })));
            assert_eq!(settings.screenshot_mode, expected, "{raw}");
        }
        let settings = ComputerUseSettings::from_object(&object(json!({ "screenshotMode": 3 })));
        assert_eq!(settings.screenshot_mode, "both");
    }

    #[test]
    fn backend_env_carries_the_screenshot_mode() {
        let mut settings = ComputerUseSettings::default();
        settings.screenshot_mode = "text".to_string();
        assert!(settings
            .backend_env()
            .iter()
            .any(|(k, v)| *k == crate::computer_use::COMPUTER_USE_SCREENSHOT_MODE_ENV && v == "text"));
    }

    #[test]
    fn wrong_types_and_unknown_isolation_fall_back() {
        let settings = ComputerUseSettings::from_object(&object(json!({
            "enabled": "yes", "allowDesktopScope": 1, "isolation": "none"
        })));
        assert_eq!(settings, ComputerUseSettings::default());
    }

    #[test]
    fn valid_values_are_read() {
        let settings = ComputerUseSettings::from_object(&object(json!({
            "enabled": true, "allowDesktopScope": true, "isolation": "window"
        })));
        assert!(settings.enabled && settings.allow_desktop_scope);
        assert_eq!(settings.isolation, "window");
    }

    #[test]
    fn backend_env_sets_scope_only_when_allowed_and_isolation_always() {
        let mut settings = ComputerUseSettings::default();
        let env = settings.backend_env();
        assert!(env.iter().any(|(k, v)| *k == crate::computer_use::COMPUTER_USE_ISOLATION_ENV && v == "hidden-desktop"));
        assert!(!env.iter().any(|(k, _)| *k == crate::computer_use::COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV));
        settings.allow_desktop_scope = true;
        assert!(settings
            .backend_env()
            .iter()
            .any(|(k, v)| *k == crate::computer_use::COMPUTER_USE_ALLOW_DESKTOP_SCOPE_ENV && v == "1"));
    }

    #[test]
    fn a_schema_zero_file_is_migrated_in_memory_and_the_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        let text = r#"{"enabled":true,"allow_desktop_scope":true}"#;
        std::fs::write(&path, text).unwrap();
        let loaded = load(&path).unwrap();
        assert!(loaded.enabled && loaded.allow_desktop_scope, "old key name is understood");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "the plugin never rewrites the file");
    }

    #[test]
    fn a_current_name_wins_over_a_stale_one_during_migration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"allow_desktop_scope":true,"allowDesktopScope":false}"#).unwrap();
        assert!(!load(&path).unwrap().allow_desktop_scope);
    }

    #[test]
    fn a_newer_schema_is_refused_not_guessed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"_schema":9,"enabled":true}"#).unwrap();
        let error = load(&path).unwrap_err();
        assert!(error.contains("newer Computer Use plugin"), "{error}");
    }

    #[test]
    fn a_non_integer_schema_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        for text in [r#"{"_schema":"1"}"#, r#"{"_schema":-1}"#, r#"{"_schema":1.5}"#] {
            std::fs::write(&path, text).unwrap();
            assert!(load(&path).is_err(), "{text}");
        }
    }

    #[test]
    fn the_current_schema_loads_normally_and_migrations_cover_every_step() {
        assert_eq!(MIGRATIONS.len() as u32, CURRENT_SCHEMA, "one step per schema bump");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"_schema":1,"enabled":true,"isolation":"window"}"#).unwrap();
        let loaded = load(&path).unwrap();
        assert!(loaded.enabled);
        assert_eq!(loaded.isolation, "window");
    }

    #[test]
    fn emergency_stop_switches_off_and_keeps_other_keys() {
        let dir = std::env::temp_dir().join(format!("cu-switch-off-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(SETTINGS_FILE);
        std::fs::write(&path, r#"{"_schema":1,"enabled":true,"isolation":"window","status":{"state":"running"}}"#).unwrap();
        assert!(switch_off(&path));
        let text = std::fs::read_to_string(&path).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["enabled"], Value::Bool(false));
        assert_eq!(value["isolation"], "window");
        assert_eq!(value["status"]["state"], "running");
        std::fs::write(&path, "{ not json").unwrap();
        assert!(!switch_off(&path), "a corrupt file must not be overwritten");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ not json");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_handles_missing_empty_and_corrupt_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SETTINGS_FILE);
        assert_eq!(load(&path).unwrap(), ComputerUseSettings::default());
        std::fs::write(&path, "  ").unwrap();
        assert_eq!(load(&path).unwrap(), ComputerUseSettings::default());
        std::fs::write(&path, "{oops").unwrap();
        assert!(load(&path).is_err());
        std::fs::write(&path, r#"{"enabled":true}"#).unwrap();
        assert!(load(&path).unwrap().enabled);
    }
}

#[cfg(test)]
mod manifest_tests {
    use serde_json::Value;

    fn manifest() -> Value {
        let text = include_str!("../plugin.json");
        serde_json::from_str(text).expect("plugin.json is valid JSON")
    }

    /// The host refuses every request whose scope the manifest did not declare, so the settings
    /// page can only read and write its settings if `host.plugin.settings` is declared.
    #[test]
    fn manifest_declares_the_scope_the_settings_page_needs() {
        let manifest = manifest();
        let permissions = manifest["extensions"]["com.poem"]["permissions"]
            .as_array()
            .expect("permissions array");
        assert!(permissions.iter().any(|p| p == "host.plugin.settings"), "{permissions:?}");
    }

    /// Every `PoemHost` method the page calls must be one the manifest's scopes cover.
    #[test]
    fn page_only_uses_plugin_settings_and_open_settings() {
        let page = include_str!("../web/index.html");
        assert!(page.contains("pluginSettings.read") || page.contains("host.pluginSettings.read"));
        for forbidden in ["chat.send", "tools.call", "settings.patch", "storage.set"] {
            assert!(!page.contains(forbidden), "page must not use {forbidden}");
        }
    }

    #[test]
    fn dialog_marker_matches_the_deep_link_the_server_emits() {
        let manifest = manifest();
        let marker = manifest["extensions"]["com.poem"]["ui"]["dialog"]["marker"].as_str().unwrap();
        let cua = include_str!("computer_use_cua.rs");
        assert!(cua.contains(marker), "server never emits {marker}");
        let tab = manifest["extensions"]["com.poem"]["ui"]["settingsTab"]["id"].as_str().unwrap();
        assert!(marker.ends_with(tab), "{marker} should deep-link tab {tab}");
    }
}
