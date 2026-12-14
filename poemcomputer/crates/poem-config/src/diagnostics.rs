//! Diagnose unknown top-level settings without discarding forward-compatible data.
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnknownSetting {
    pub key: String,
    pub suggestion: Option<String>,
}

impl std::fmt::Display for UnknownSetting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unrecognized setting {:?}; it may have no effect",
            self.key
        )?;
        if let Some(suggestion) = &self.suggestion {
            write!(f, "; did you mean {suggestion:?}?")?;
        }
        Ok(())
    }
}

// Legacy runtime extensions deliberately live in ProjectConfig::legacy_extra.
const EXTENSIONS: &[&str] = &[
    crate::scope_registry::PERMISSION_PRESET_DEFINITIONS_KEY,
    "memoryLocalServices",
    "memoryMode",
    "memoryCrossSession",
    "memoryCubeScope",
    "memoryInternal",
    "memoryEmbedding",
    "memoryGraph",
    "memoryVector",
    "memoryScheduler",
    "memoryReader",
    "memoryCubeReader",
    "memoryCubeExtractionReader",
    "memoryRecallLlm",
    "memoryProcessLlm",
    "memoryStructureLlm",
    "memoryReranker",
    "memorySourcePreferences",
    "memoryPreferenceDedup",
    "runtimePreferences",
    // Legacy/runtime settings consumed outside ProjectConfig's structured
    // fields, plus GUI-owned settings preserved by the shared loader.
    "customReasoningEffort",
    "pluginMarketplaceUrl",
    "pluginMarketplacePublicKey",
    "sandboxPolicyReplacement",
    "gui",
    // Per-server MCP sandbox consents, owned by `mcp_consent` and read straight
    // from the user-level file. Never merged from workspace/project settings.
    "mcpServerConsents",
];

pub fn unknown_setting_keys(value: &serde_json::Value) -> Vec<UnknownSetting> {
    let Some(object) = value.as_object() else {
        return Vec::new();
    };
    let mut known = crate::commands::configuration_key_roots()
        .into_iter()
        .map(str::to_string)
        .collect::<BTreeSet<_>>();
    known.extend(EXTENSIONS.iter().map(|key| (*key).to_string()));
    known.extend(
        crate::schema::STRUCTURED_PROJECT_CONFIG_KEYS
            .iter()
            .map(|key| (*key).to_string()),
    );
    // Include serialized native field names as well as CLI spellings/aliases.
    if let Ok(serde_json::Value::Object(defaults)) =
        serde_json::to_value(crate::ProjectConfig::default())
    {
        known.extend(defaults.into_iter().map(|(key, _)| key));
    }
    object
        .keys()
        .filter(|key| {
            !key.starts_with("__")
                && !known.contains(*key)
                && !crate::schema::is_structured_project_config_key(key)
        })
        .map(|key| {
            let suggestion = if key.chars().count() <= 80 {
                known
                    .iter()
                    .map(|candidate| (distance(key, candidate), candidate))
                    .filter(|(distance, _)| *distance <= 2)
                    .min()
                    .map(|(_, candidate)| candidate.clone())
            } else {
                None
            };
            UnknownSetting {
                key: key.clone(),
                suggestion,
            }
        })
        .collect()
}

fn distance(left: &str, right: &str) -> usize {
    let right = right.chars().collect::<Vec<_>>();
    let mut row = (0..=right.len()).collect::<Vec<_>>();
    for (index, character) in left.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = index + 1;
        for (column, other) in right.iter().enumerate() {
            let old = row[column + 1];
            row[column + 1] = (diagonal + usize::from(character != *other))
                .min(row[column] + 1)
                .min(old + 1);
            diagonal = old;
        }
    }
    row[right.len()]
}

pub(crate) fn report(path: &std::path::Path, value: &serde_json::Value) {
    for warning in unknown_setting_keys(value) {
        eprintln!("[poem-config] {}: {warning}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_keys_are_visible_without_losing_legacy_extensions_or_values() {
        let raw = serde_json::json!({"permisionMode":"plan", "mcpServrs":{}, "futureExtension":{"token":"secret"}, "memoryLocalServices":{}, "runtimePreferences":{}, "allowedTools":[]});
        let warnings = unknown_setting_keys(&raw);
        assert_eq!(warnings.len(), 3);
        assert_eq!(
            warnings
                .iter()
                .find(|warning| warning.key == "permisionMode")
                .unwrap()
                .suggestion
                .as_deref(),
            Some("permissionMode")
        );
        assert_eq!(
            warnings
                .iter()
                .find(|warning| warning.key == "mcpServrs")
                .unwrap()
                .suggestion
                .as_deref(),
            Some("mcpServers")
        );
        assert!(
            !warnings
                .iter()
                .map(ToString::to_string)
                .collect::<String>()
                .contains("secret")
        );
        let parsed = crate::loader::project_from_settings_overlay(&raw).unwrap();
        assert_eq!(parsed.legacy_extra["futureExtension"]["token"], "secret");
    }

    #[test]
    fn supported_legacy_and_gui_settings_are_not_reported_as_unknown() {
        let raw = serde_json::json!({
            "customReasoningEffort": "xhigh",
            "gui": {"appearance": {"radius": 7}},
            "pluginMarketplaceUrl": "https://market.example",
            "pluginMarketplacePublicKey": "public-key",
            "sandboxPolicyReplacement": true,
            "permissionPresetDefinitions": [{"id":"ask_external", "level":"ask_external"}],
        });
        assert!(unknown_setting_keys(&raw).is_empty());
    }

    #[test]
    fn mcp_server_consents_are_not_reported_as_unknown() {
        let raw = serde_json::json!({
            "mcpServerConsents": {
                "0123abcd": {"name": "docs", "command": "npx", "args": ["-y", "docs"], "granted_at": "2026-11-07T00:00:00Z"}
            }
        });
        assert!(unknown_setting_keys(&raw).is_empty());
    }
}
