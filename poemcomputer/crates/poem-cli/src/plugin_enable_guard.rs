//! Bounded per-key configuration bindings for already loaded plugin code.
use poem_config::commands::{PluginSettingSnapshot, read_plugin_setting_snapshots};
use poem_i18n::t;
use std::{collections::BTreeSet, path::PathBuf};

pub(super) struct EnableGuard {
    keys: Vec<String>,
    files: Vec<(PathBuf, Vec<PluginSettingSnapshot>)>,
}
impl EnableGuard {
    pub(super) fn capture(
        context: &crate::CliContext,
        keys: BTreeSet<String>,
    ) -> Result<Self, String> {
        let keys: Vec<_> = keys.into_iter().collect();
        let mut paths = BTreeSet::new();
        paths.extend(context.runtime_config.loaded_files.iter().cloned());
        paths.extend(
            context
                .runtime_config
                .settings_sources
                .iter()
                .filter_map(|source| source.path.clone()),
        );
        for source in ["user", "project", "local"] {
            if let Ok(path) = crate::config::get_config_path_for_source(context, Some(source)) {
                paths.insert(path);
            }
        }
        // Legacy security TOML files cannot declare enabledPlugins and do not
        // participate in plugin activation. Never parse them as settings JSON.
        paths.retain(|path| {
            !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        });
        if paths.len() > 64 {
            return Err(t("cli.pluginEnableGuard.tooManyFiles"));
        }
        let mut files = Vec::new();
        for path in paths {
            let snapshots =
                read_plugin_setting_snapshots(&path, &keys).map_err(|error| error.to_string())?;
            for source in context
                .runtime_config
                .settings_sources
                .iter()
                .filter(|source| source.path.as_ref() == Some(&path))
            {
                for (key, snapshot) in keys.iter().zip(&snapshots) {
                    if snapshot.value.as_ref() != source.config.enabled_plugins_raw.get(key) {
                        return Err(t("cli.pluginEnableGuard.changedSinceLoad"));
                    }
                }
            }
            files.push((path, snapshots));
        }
        Ok(Self { keys, files })
    }
    pub(super) fn check(&self) -> Result<(), String> {
        for (path, expected) in &self.files {
            let current = read_plugin_setting_snapshots(path, &self.keys)
                .map_err(|error| error.to_string())?;
            if &current != expected {
                return Err(t("cli.pluginEnableGuard.changedReconnect"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_paths_are_read_only_and_new_overlays_revoke() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("missing").join("settings.json");
        let keys = vec!["fixture".to_string()];
        let expected = read_plugin_setting_snapshots(&path, &keys).unwrap();
        assert!(!path.parent().unwrap().exists());
        let guard = EnableGuard {
            keys,
            files: vec![(path.clone(), expected)],
        };
        guard.check().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, r#"{"enabledPlugins":{"fixture":false}}"#).unwrap();
        assert!(guard.check().is_err());
    }
    #[test]
    fn unrelated_keys_preserve_lease_but_aba_revokes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let write = |value| {
            poem_config::commands::mutate_json_config_atomic(&path, |root| {
                root.insert("enabledPlugins".into(), value);
                Ok(())
            })
            .unwrap()
        };
        write(serde_json::json!({"fixture":true}));
        let keys = vec!["fixture".into()];
        let expected = read_plugin_setting_snapshots(&path, &keys).unwrap();
        let guard = EnableGuard {
            keys,
            files: vec![(path.clone(), expected)],
        };
        write(serde_json::json!({"fixture":true,"other":false}));
        guard.check().unwrap();
        write(serde_json::json!({"fixture":false}));
        write(serde_json::json!({"fixture":true}));
        assert!(guard.check().is_err());
    }
}
