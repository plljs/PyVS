//! 插件 userConfig option 合并与 prompt-safe 视图。
//!
//! TS `pluginOptionsStorage.ts` 会把 settings 中的非敏感 option 与
//! secureStorage 中的敏感 option 合并，且 secureStorage 在同名键冲突时优先。

use crate::manifest::PluginManifest;
use poem_skills::SkillPluginUserConfig;
use serde_json::Value;
use std::collections::BTreeMap;

/// 按 TS `loadPluginOptions(pluginId)` 合并 settings 与 secureStorage 的值。
///
/// `settings_options` 对应 `settings.pluginConfigs[pluginId].options`，
/// `secure_options` 对应 `secureStorage.pluginSecrets[pluginId]`。如果用户手工
/// 编辑导致同名键同时存在，TS 信任更安全的来源，所以 secure 值覆盖 settings。
pub fn merge_plugin_option_values(
    settings_options: &BTreeMap<String, Value>,
    secure_options: &BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    let mut merged = settings_options.clone();
    merged.extend(
        secure_options
            .iter()
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    merged
}

/// 构造 skill/command prompt 中可安全替换 `${user_config.KEY}` 的视图。
///
/// 敏感字段只保留 `sensitive = true` 标记，`poem-tools` 会把其替换为说明性占位，
/// 不把真实 secret 放入模型上下文。非敏感字段从 TS 合并后的 option map 取值。
pub fn plugin_prompt_user_config(
    manifest: &PluginManifest,
    settings_options: &BTreeMap<String, Value>,
    secure_options: &BTreeMap<String, Value>,
) -> Vec<SkillPluginUserConfig> {
    let merged = merge_plugin_option_values(settings_options, secure_options);
    let mut user_config = manifest
        .user_config
        .iter()
        .map(|(key, schema)| SkillPluginUserConfig {
            key: key.clone(),
            value: if schema.sensitive {
                None
            } else {
                merged.get(key).map(ts_string_value)
            },
            sensitive: schema.sensitive,
        })
        .collect::<Vec<_>>();
    user_config.sort_by(|left, right| left.key.cmp(&right.key));
    user_config
}

/// 将 JSON option 值转换为 TS `String(value)` 等价字符串。
pub fn ts_string_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        Value::String(value) => value.clone(),
        Value::Array(items) => items
            .iter()
            .map(ts_string_value)
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{PluginManifest, PluginUserConfigOption, UserConfigValueType};

    #[test]
    fn merge_plugin_option_values_secure_wins_like_ts_storage() {
        let mut settings = BTreeMap::new();
        settings.insert("MODE".to_string(), Value::String("settings".to_string()));
        settings.insert("ONLY_SETTINGS".to_string(), Value::Bool(true));
        let mut secure = BTreeMap::new();
        secure.insert("MODE".to_string(), Value::String("secure".to_string()));
        secure.insert("TOKEN".to_string(), Value::String("secret".to_string()));

        let merged = merge_plugin_option_values(&settings, &secure);

        assert_eq!(merged["MODE"], Value::String("secure".to_string()));
        assert_eq!(merged["ONLY_SETTINGS"], Value::Bool(true));
        assert_eq!(merged["TOKEN"], Value::String("secret".to_string()));
    }

    #[test]
    fn ts_string_value_matches_javascript_string_conversion_for_supported_values() {
        assert_eq!(ts_string_value(&Value::Null), "null");
        assert_eq!(ts_string_value(&Value::Bool(false)), "false");
        assert_eq!(
            ts_string_value(&Value::Array(vec![
                Value::String("a".to_string()),
                Value::Number(2.into())
            ])),
            "a,2"
        );
        assert_eq!(
            ts_string_value(&serde_json::json!({"nested": true})),
            "[object Object]"
        );
    }

    #[test]
    fn plugin_prompt_user_config_secure_wins_but_sensitive_value_is_not_exposed() {
        let mut manifest = PluginManifest::new("demo", "1.0.0", "index.js", Vec::new()).unwrap();
        manifest.user_config.insert(
            "MODE".to_string(),
            PluginUserConfigOption {
                value_type: UserConfigValueType::String,
                title: "Mode".to_string(),
                description: "Mode".to_string(),
                required: false,
                default: None,
                multiple: false,
                sensitive: false,
                min: None,
                max: None,
            },
        );
        manifest.user_config.insert(
            "TOKEN".to_string(),
            PluginUserConfigOption {
                value_type: UserConfigValueType::String,
                title: "Token".to_string(),
                description: "Token".to_string(),
                required: false,
                default: None,
                multiple: false,
                sensitive: true,
                min: None,
                max: None,
            },
        );
        let mut settings = BTreeMap::new();
        settings.insert("MODE".to_string(), Value::String("settings".to_string()));
        settings.insert("TOKEN".to_string(), Value::String("plaintext".to_string()));
        let mut secure = BTreeMap::new();
        secure.insert("MODE".to_string(), Value::String("secure-mode".to_string()));
        secure.insert(
            "TOKEN".to_string(),
            Value::String("secret-token".to_string()),
        );

        let user_config = plugin_prompt_user_config(&manifest, &settings, &secure);

        let mode = user_config.iter().find(|item| item.key == "MODE").unwrap();
        assert_eq!(mode.value.as_deref(), Some("secure-mode"));
        assert!(!mode.sensitive);
        let token = user_config.iter().find(|item| item.key == "TOKEN").unwrap();
        assert_eq!(token.value, None);
        assert!(token.sensitive);
    }
}
