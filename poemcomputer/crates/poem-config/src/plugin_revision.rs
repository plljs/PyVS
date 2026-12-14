//! Per-key writer stamps. Callers hold the shared configuration OS lock.
use crate::ConfigError;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginSettingSnapshot {
    pub value: Option<Value>,
    pub token: String,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    sequence: u64,
    token: String,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Versions {
    version: u32,
    sequence: u64,
    floor: String,
    entries: BTreeMap<String, Entry>,
}
/// Immutable bounded writer history. No configuration payloads are retained.
#[derive(Clone, PartialEq, Eq)]
pub struct ActivationRevisionSnapshot(Versions);
fn activation_key(field: &str, name: &str) -> String {
    format!(
        "\0activation:{}",
        serde_json::to_string(&(field, name)).unwrap()
    )
}
impl ActivationRevisionSnapshot {
    pub fn token(&self, field: &str, name: &str) -> String {
        self.0
            .entries
            .get(&key(&activation_key(field, name)))
            .map(|entry| entry.token.clone())
            .unwrap_or_else(|| self.0.floor.clone())
    }
}
pub fn read_activation_revision_snapshot(
    config: &Path,
) -> Result<ActivationRevisionSnapshot, ConfigError> {
    for _ in 0..3 {
        let first = Versions::load(config)?;
        if first == Versions::load(config)? {
            return Ok(ActivationRevisionSnapshot(first));
        }
    }
    Err(error(config, "Activation revisions changed while reading"))
}
pub(crate) fn activation_projection(root: &Map<String, Value>) -> BTreeMap<String, Value> {
    let mut result = BTreeMap::new();
    if let Some(Value::Object(servers)) = root.get("mcpServers") {
        for (name, value) in servers {
            result.insert(activation_key("mcpServers", name), value.clone());
        }
    }
    if let Some(value) = root.get("enableAllProjectMcpServers") {
        result.insert(
            activation_key("enableAllProjectMcpServers", ""),
            value.clone(),
        );
    }
    for field in ["disabledMcpjsonServers", "disabledSkills"] {
        if let Some(Value::Array(names)) = root.get(field) {
            for name in names.iter().filter_map(Value::as_str) {
                let name = if field == "disabledSkills" {
                    name.trim().to_ascii_lowercase()
                } else {
                    name.to_owned()
                };
                if !name.is_empty() {
                    result.insert(activation_key(field, &name), Value::Bool(true));
                }
            }
        }
    }
    result
}
pub(crate) fn activation_changed(
    config: &Path,
    before: &BTreeMap<String, Value>,
    after: &BTreeMap<String, Value>,
) -> Result<(), ConfigError> {
    if before == after {
        return Ok(());
    }
    let keys: BTreeSet<_> = before.keys().chain(after.keys()).collect();
    if keys.len() > 8192 {
        return Err(error(config, "Activation writer key budget exceeded"));
    }
    let mut versions = Versions::load(config)?;
    for id in keys {
        if before.get(id) != after.get(id) {
            versions.note(config, id, uuid::Uuid::new_v4().to_string())?;
        }
    }
    versions.persist(config)
}
impl Default for Versions {
    fn default() -> Self {
        Self {
            version: 1,
            sequence: 0,
            floor: "initial".into(),
            entries: BTreeMap::new(),
        }
    }
}
fn key(id: &str) -> String {
    format!("{:x}", Sha256::digest(id.as_bytes()))
}
fn path(config: &Path) -> PathBuf {
    let mut name = config.file_name().unwrap_or_default().to_os_string();
    name.push(".plugin-revisions.json");
    config.with_file_name(name)
}
fn error(config: &Path, reason: impl ToString) -> ConfigError {
    ConfigError::Io {
        path: path(config),
        reason: reason.to_string(),
    }
}
impl Versions {
    pub(crate) fn load(config: &Path) -> Result<Self, ConfigError> {
        let path = path(config);
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(error(
                config,
                "Plugin setting revision file cannot be a symlink",
            ));
        }
        let file = match std::fs::File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(error(config, e)),
        };
        let mut bytes = Vec::new();
        file.take(1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| error(config, e))?;
        if bytes.len() > 1024 * 1024 {
            return Err(error(config, "Plugin setting revision budget exceeded"));
        }
        let state: Self = serde_json::from_slice(&bytes).map_err(|_| {
            error(
                config,
                "Plugin setting revisions are damaged; preserve files for recovery",
            )
        })?;
        if state.version != 1
            || state.entries.len() > 4096
            || (state.floor != "initial" && uuid::Uuid::parse_str(&state.floor).is_err())
            || state.entries.iter().any(|(id, entry)| {
                id.len() != 64
                    || !id.bytes().all(|b| b.is_ascii_hexdigit())
                    || entry.sequence > state.sequence
                    || uuid::Uuid::parse_str(&entry.token).is_err()
            })
        {
            return Err(error(config, "Invalid plugin setting revisions"));
        }
        Ok(state)
    }
    pub(crate) fn snapshot(
        &self,
        root: &Map<String, Value>,
        id: &str,
    ) -> Result<PluginSettingSnapshot, ConfigError> {
        let value = match root.get("enabledPlugins") {
            None => None,
            Some(Value::Object(entries)) => entries.get(id).cloned(),
            Some(_) => {
                return Err(ConfigError::InvalidField {
                    field: "enabledPlugins".into(),
                    reason: "expected object".into(),
                });
            }
        };
        Ok(PluginSettingSnapshot {
            value,
            token: self
                .entries
                .get(&key(id))
                .map(|entry| entry.token.clone())
                .unwrap_or_else(|| self.floor.clone()),
        })
    }
    pub(crate) fn note(
        &mut self,
        config: &Path,
        id: &str,
        token: String,
    ) -> Result<(), ConfigError> {
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| error(config, "Plugin setting revision counter exhausted"))?;
        self.entries.insert(
            key(id),
            Entry {
                sequence: self.sequence,
                token,
            },
        );
        while self.entries.len() > 4096 {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, entry)| entry.sequence)
                .unwrap()
                .0
                .clone();
            self.entries.remove(&oldest);
            self.floor = uuid::Uuid::new_v4().to_string();
        }
        Ok(())
    }
    pub(crate) fn persist(&self, config: &Path) -> Result<(), ConfigError> {
        let bytes = serde_json::to_vec(self).map_err(|e| error(config, e))?;
        if bytes.len() > 1024 * 1024 {
            return Err(error(config, "Plugin setting revision budget exceeded"));
        }
        crate::private_file::write_atomic(&path(config), &bytes).map_err(|e| error(config, e))
    }
}
pub(crate) fn changed(
    config: &Path,
    before: Option<&Value>,
    after: Option<&Value>,
    explicit_all: bool,
) -> Result<(), ConfigError> {
    if before == after && !explicit_all {
        return Ok(());
    }
    let old = before.and_then(Value::as_object);
    let new = after.and_then(Value::as_object);
    let ids: BTreeSet<_> = old
        .into_iter()
        .flat_map(|map| map.keys())
        .chain(new.into_iter().flat_map(|map| map.keys()))
        .collect();
    let mut state = None;
    for id in ids {
        if explicit_all || old.and_then(|map| map.get(id)) != new.and_then(|map| map.get(id)) {
            if state.is_none() {
                state = Some(Versions::load(config)?);
            }
            state
                .as_mut()
                .unwrap()
                .note(config, id, uuid::Uuid::new_v4().to_string())?;
        }
    }
    // Publish ownership first. An interrupted config replacement conservatively
    // changes ownership rather than allowing another transaction to overwrite it.
    if let Some(state) = state {
        state.persist(config)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{
        PluginSettingGuard, mutate_json_config_atomic, mutate_json_config_atomic_with_plugin_intent,
    };
    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let path = std::env::temp_dir()
                .join(format!("poem-plugin-revisions-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn activation_stamps_are_read_only_isolated_and_fail_closed_on_damage() {
        let temp = TestDir::new();
        let config = temp.path().join("missing/settings.json");
        read_activation_revision_snapshot(&config).unwrap();
        assert!(!config.parent().unwrap().exists());
        mutate_json_config_atomic(&config, |root| {
            root.insert("enabledPlugins".into(), serde_json::json!({"base":true}));
            root.insert(
                "mcpServers".into(),
                serde_json::json!({"docs":{"command":"node"}}),
            );
            Ok(())
        })
        .unwrap();
        let plugin = PluginSettingGuard::lock(&config, "base")
            .unwrap()
            .snapshot()
            .unwrap();
        let before = read_activation_revision_snapshot(&config).unwrap();
        mutate_json_config_atomic(&config, |root| {
            root["mcpServers"]["other"] = serde_json::json!({"command":"other"});
            root.insert("disabledSkills".into(), serde_json::json!([" REVIEW "]));
            Ok(())
        })
        .unwrap();
        let current = read_activation_revision_snapshot(&config).unwrap();
        assert_eq!(
            before.token("mcpServers", "docs"),
            current.token("mcpServers", "docs")
        );
        assert_ne!(
            before.token("disabledSkills", "review"),
            current.token("disabledSkills", "review")
        );
        assert_eq!(
            plugin,
            PluginSettingGuard::lock(&config, "base")
                .unwrap()
                .snapshot()
                .unwrap()
        );
        std::fs::write(super::path(&config), b"damaged").unwrap();
        assert!(read_activation_revision_snapshot(&config).is_err());
    }
    #[test]
    fn per_key_stamps_track_same_value_intent_and_aba_but_not_unrelated_updates() {
        let temp = TestDir::new();
        let path = temp.path().join("settings.json");
        mutate_json_config_atomic(&path, |root| {
            root.insert("enabledPlugins".into(), serde_json::json!({"base":true}));
            Ok(())
        })
        .unwrap();
        let before = PluginSettingGuard::lock(&path, "base")
            .unwrap()
            .snapshot()
            .unwrap();
        mutate_json_config_atomic(&path, |root| {
            root.insert("theme".into(), "dark".into());
            root["enabledPlugins"]["other"] = false.into();
            Ok(())
        })
        .unwrap();
        assert_eq!(
            PluginSettingGuard::lock(&path, "base")
                .unwrap()
                .snapshot()
                .unwrap(),
            before
        );
        mutate_json_config_atomic_with_plugin_intent(&path, true, |_| Ok(())).unwrap();
        let same = PluginSettingGuard::lock(&path, "base")
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(same.value, before.value);
        assert_ne!(same.token, before.token);
        for value in [false, true] {
            mutate_json_config_atomic(&path, |root| {
                root["enabledPlugins"]["base"] = value.into();
                Ok(())
            })
            .unwrap();
        }
        let aba = PluginSettingGuard::lock(&path, "base")
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(aba.value, before.value);
        assert_ne!(aba.token, same.token);
    }
    #[test]
    fn metadata_is_bounded_and_pruned_tokens_never_return_to_initial() {
        let temp = TestDir::new();
        let path = temp.path().join("settings.json");
        let mut state = Versions::default();
        for n in 0..4100 {
            state
                .note(
                    &path,
                    &format!("plugin-{n}"),
                    uuid::Uuid::new_v4().to_string(),
                )
                .unwrap();
        }
        assert_eq!(state.entries.len(), 4096);
        assert_ne!(state.floor, "initial");
        state.persist(&path).unwrap();
        let loaded = Versions::load(&path).unwrap();
        assert_eq!(loaded.entries.len(), 4096);
        assert_eq!(
            loaded.snapshot(&Map::new(), "plugin-0").unwrap().token,
            state.floor
        );
        let raw = std::fs::read_to_string(super::path(&path)).unwrap();
        assert!(!raw.contains("plugin-0"));
        assert!(raw.len() < 1024 * 1024);
    }
    #[test]
    fn damaged_revisions_preserve_config_and_do_not_block_unrelated_writes() {
        let temp = TestDir::new();
        let path = temp.path().join("settings.json");
        std::fs::write(&path, r#"{"enabledPlugins":{"base":true}}"#).unwrap();
        std::fs::write(super::path(&path), b"damaged").unwrap();
        let before = std::fs::read(&path).unwrap();
        assert!(PluginSettingGuard::lock(&path, "base").is_err());
        assert!(
            mutate_json_config_atomic(&path, |root| {
                root["enabledPlugins"]["base"] = false.into();
                Ok(())
            })
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        mutate_json_config_atomic(&path, |root| {
            root.insert("theme".into(), "dark".into());
            Ok(())
        })
        .unwrap();
    }
}
