//! One registry for config get/set/reset/list. Keep validation and persistence
//! beside the getter so adding a key cannot drift across separate key tables.
use super::*;

type JsonObject = serde_json::Map<String, serde_json::Value>;
type Setter = fn(&mut ProjectConfig, &str, &str) -> Result<(), ConfigError>;
type Writer = fn(&mut JsonObject, &ProjectConfig, &str) -> Result<(), ConfigError>;
type Resetter = fn(&mut JsonObject, &str) -> Result<(), ConfigError>;
pub(super) struct ConfigKey {
    pub name: &'static str,
    pub get: fn(&ResolvedConfig) -> Result<String, ConfigError>,
    pub set: Option<Setter>,
    pub write: Option<Writer>,
    pub reset: Option<Resetter>,
}

pub(super) const CONFIG_KEYS: &[ConfigKey] = &[
    ConfigKey {
        name: "$schema",
        get: |config| Ok(config.project.schema_url.clone().unwrap_or_default()),
        set: Some(|config, key, value| {
            {
                config.schema_url = parse_settings_schema_url_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "$schema", &config.schema_url);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("$schema");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "language",
        get: |config| Ok(config.project.language.clone()),
        set: Some(|config, _key, value| {
            {
                config.language = crate::schema::canonicalize_language(value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                root.insert(
                    "language".to_string(),
                    serde_json::Value::String(config.language.clone()),
                );
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("language");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.format",
        get: |config| Ok(config.project.api.format.clone()),
        set: Some(|config, _key, value| {
            {
                config.api.format = value.to_string();
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                api_object_mut(root)?.insert(
                    "format".to_string(),
                    serde_json::Value::String(config.api.format.clone()),
                );
            };
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.provider",
        get: |config| Ok(config.project.api.provider.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.api.provider = Some(value.to_string());
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_api_string(root, "provider", &config.api.provider)?;
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.base_url",
        get: |config| Ok(config.project.api.base_url.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.api.base_url = Some(value.to_string());
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_api_string(root, "baseUrl", &config.api.base_url)?;
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.api_key",
        get: |config| Ok(redact_secret(config.project.api.api_key.as_deref())),
        set: Some(|config, _key, value| {
            {
                config.api.api_key = Some(value.to_string());
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_api_string(root, "apiKey", &config.api.api_key)?;
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.model",
        get: |config| Ok(config.project.api.model.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.api.model = Some(value.to_string());
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_api_string(root, "model", &config.api.model)?;
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.max_tokens",
        get: |config| {
            Ok(config
                .project
                .api
                .max_tokens
                .map(|v| v.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.api.max_tokens = Some(parse_u32_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(value) = config.api.max_tokens {
                    api_object_mut(root)?.insert(
                        "maxTokens".to_string(),
                        serde_json::Value::Number(value.into()),
                    );
                }
            };
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.temperature",
        get: |config| {
            Ok(config
                .project
                .api
                .temperature
                .map(|v| format!("{v}"))
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.api.temperature = Some(parse_f64_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(value) = config.api.temperature
                    && let Some(number) = serde_json::Number::from_f64(value)
                {
                    api_object_mut(root)?
                        .insert("temperature".to_string(), serde_json::Value::Number(number));
                }
            };
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.top_p",
        get: |config| {
            Ok(config
                .project
                .api
                .top_p
                .map(|v| format!("{v}"))
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.api.top_p = Some(parse_f64_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(value) = config.api.top_p
                    && let Some(number) = serde_json::Number::from_f64(value)
                {
                    api_object_mut(root)?
                        .insert("topP".to_string(), serde_json::Value::Number(number));
                }
            };
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.timeout_ms",
        get: |config| {
            Ok(config
                .project
                .api
                .timeout_ms
                .map(|v| v.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.api.timeout_ms = Some(parse_u64_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(value) = config.api.timeout_ms {
                    api_object_mut(root)?.insert(
                        "timeout".to_string(),
                        serde_json::Value::Number(value.into()),
                    );
                }
            };
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.retry_count",
        get: |config| {
            Ok(config
                .project
                .api
                .retry_count
                .map(|v| v.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.api.retry_count = Some(parse_u32_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(value) = config.api.retry_count {
                    api_object_mut(root)?
                        .insert("retry".to_string(), serde_json::Value::Number(value.into()));
                }
            };
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "api.proxy_url",
        get: |config| Ok(config.project.api.proxy_url.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.api.proxy_url = Some(value.to_string());
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_api_string(root, "proxy", &config.api.proxy_url)?;
            Ok(())
        }),
        reset: Some(|root, normalized_key| {
            {
                let json_key = match normalized_key {
                    "api.format" => "format",
                    "api.provider" => "provider",
                    "api.base_url" => "baseUrl",
                    "api.api_key" => "apiKey",
                    "api.model" => "model",
                    "api.max_tokens" => "maxTokens",
                    "api.temperature" => "temperature",
                    "api.top_p" => "topP",
                    "api.timeout_ms" => "timeout",
                    "api.retry_count" => "retry",
                    "api.proxy_url" => "proxy",
                    other => {
                        eprintln!(
                            "[poem-config] warning: unmapped API key '{}' — skipping removal from JSON config",
                            other
                        );
                        other
                    }
                };
                if normalized_key.starts_with("api.") {
                    if let Some(api) = root.get_mut("api").and_then(|v| v.as_object_mut()) {
                        api.remove(json_key);
                    }
                    sync_api_field_aliases(
                        root,
                        normalized_key.trim_start_matches("api."),
                        serde_json::Value::Null,
                    );
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "hasAcknowledgedCostThreshold",
        get: |config| Ok(config.project.has_acknowledged_cost_threshold.to_string()),
        set: None,
        write: None,
        reset: None,
    },
    ConfigKey {
        name: "idleReturnDismissed",
        get: |config| Ok(config.project.idle_return_dismissed.to_string()),
        set: None,
        write: None,
        reset: None,
    },
    ConfigKey {
        name: "diffTool",
        get: |config| Ok(config.project.diff_tool.clone()),
        set: Some(|config, _key, value| {
            {
                config.diff_tool = value.to_string();
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                root.insert(
                    "diffTool".to_string(),
                    serde_json::Value::String(config.diff_tool.clone()),
                );
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("diffTool");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "plansDirectory",
        get: |config| Ok(config.project.plans_directory.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.plans_directory = if value.trim().is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "plansDirectory", &config.plans_directory)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("plansDirectory");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "autoConnectIde",
        get: |config| {
            Ok(config
                .project
                .auto_connect_ide
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.auto_connect_ide = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(root, "autoConnectIde", config.auto_connect_ide);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("autoConnectIde");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "autoInstallIdeExtension",
        get: |config| {
            Ok(config
                .project
                .auto_install_ide_extension
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.auto_install_ide_extension = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "autoInstallIdeExtension",
                config.auto_install_ide_extension,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("autoInstallIdeExtension");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "hasIdeAutoConnectDialogBeenShown",
        get: |config| {
            Ok(config
                .project
                .has_ide_auto_connect_dialog_been_shown
                .to_string())
        },
        set: Some(|config, key, value| {
            {
                config.has_ide_auto_connect_dialog_been_shown = parse_bool_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                root.insert(
                    "hasIdeAutoConnectDialogBeenShown".to_string(),
                    serde_json::Value::Bool(config.has_ide_auto_connect_dialog_been_shown),
                );
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("hasIdeAutoConnectDialogBeenShown");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "alwaysThinkingEnabled",
        get: |config| {
            Ok(config
                .project
                .always_thinking_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.always_thinking_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "alwaysThinkingEnabled",
                config.always_thinking_enabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("alwaysThinkingEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "outputStyle",
        get: |config| Ok(config.project.output_style.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.output_style = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "outputStyle", &config.output_style);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("outputStyle");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "proactivity",
        get: |config| {
            Ok(config
                .project
                .proactivity
                .map(|level| level.as_str().to_string())
                .unwrap_or_default())
        },
        set: Some(|config, _, value| {
            config.proactivity = Some(
                serde_json::from_value(serde_json::Value::String(value.into())).map_err(
                    |error| ConfigError::InvalidField {
                        field: "proactivity".into(),
                        reason: error.to_string(),
                    },
                )?,
            );
            Ok(())
        }),
        write: Some(|root, config, _| {
            if let Some(level) = config.proactivity {
                root.insert("proactivity".into(), serde_json::json!(level));
            } else {
                root.remove("proactivity");
            }
            Ok(())
        }),
        reset: Some(|root, _| {
            root.remove("proactivity");
            Ok(())
        }),
    },
    ConfigKey {
        name: "advisorModel",
        get: |config| Ok(config.project.advisor_model.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.advisor_model = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "advisorModel", &config.advisor_model);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("advisorModel");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "fastMode",
        get: |config| {
            Ok(config
                .project
                .fast_mode
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.fast_mode = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(root, "fastMode", config.fast_mode);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("fastMode");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "fastModePerSessionOptIn",
        get: |config| {
            Ok(config
                .project
                .fast_mode_per_session_opt_in
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.fast_mode_per_session_opt_in = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "fastModePerSessionOptIn",
                config.fast_mode_per_session_opt_in,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("fastModePerSessionOptIn");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "agent",
        get: |config| Ok(config.project.agent.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.agent = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "agent", &config.agent);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("agent");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "minimumVersion",
        get: |config| Ok(config.project.minimum_version.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.minimum_version = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "minimumVersion", &config.minimum_version)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("minimumVersion");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "pluginTrustMessage",
        get: |config| {
            Ok(config
                .project
                .plugin_trust_message
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, _key, value| {
            {
                config.plugin_trust_message = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "pluginTrustMessage", &config.plugin_trust_message)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("pluginTrustMessage");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "apiKeyHelper",
        get: |config| Ok(config.project.api_key_helper.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.api_key_helper = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "apiKeyHelper", &config.api_key_helper);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("apiKeyHelper");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "awsCredentialExport",
        get: |config| {
            Ok(config
                .project
                .aws_credential_export
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, _key, value| {
            {
                config.aws_credential_export = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "awsCredentialExport", &config.aws_credential_export)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("awsCredentialExport");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "awsAuthRefresh",
        get: |config| Ok(config.project.aws_auth_refresh.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.aws_auth_refresh = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "awsAuthRefresh", &config.aws_auth_refresh)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("awsAuthRefresh");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "gcpAuthRefresh",
        get: |config| Ok(config.project.gcp_auth_refresh.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.gcp_auth_refresh = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "gcpAuthRefresh", &config.gcp_auth_refresh)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("gcpAuthRefresh");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "xaaIdp",
        get: |config| {
            Ok(config
                .project
                .xaa_idp
                .as_ref()
                .map(xaa_idp_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.xaa_idp = parse_xaa_idp_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(
                root,
                "xaaIdp",
                config
                    .xaa_idp
                    .as_ref()
                    .map(|value| serde_json::to_value(value).unwrap_or(serde_json::Value::Null)),
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("xaaIdp");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "sandbox",
        get: |config| {
            Ok(config
                .project
                .sandbox
                .as_ref()
                .map(sandbox_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.sandbox = parse_sandbox_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(root, "sandbox", config.sandbox.clone())?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("sandbox");
                root.remove("sandboxPolicyReplacement");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "hooks",
        get: |config| {
            Ok(config
                .project
                .hooks
                .as_ref()
                .map(hooks_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.hooks = parse_hooks_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(root, "hooks", config.hooks.clone())?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("hooks");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "env",
        get: |config| {
            Ok(serde_json::to_string(&config.project.env).unwrap_or_else(|_| "{}".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.env = parse_env_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_string_map(root, "env", &config.env);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("env");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "remote.defaultEnvironmentId",
        get: |config| {
            Ok(config
                .project
                .remote_default_environment_id
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, _key, value| {
            {
                config.remote_default_environment_id =
                    parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_remote_string(
                root,
                "defaultEnvironmentId",
                &config.remote_default_environment_id,
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                if let Some(remote) = root
                    .get_mut("remote")
                    .and_then(|value| value.as_object_mut())
                {
                    remote.remove("defaultEnvironmentId");
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "worktree.symlinkDirectories",
        get: |config| {
            Ok({
                serde_json::to_string(&config.project.worktree_symlink_directories)
                    .unwrap_or_else(|_| "[]".to_string())
            })
        },
        set: Some(|config, key, value| {
            {
                config.worktree_symlink_directories = parse_string_array_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_worktree_string_array(
                root,
                "symlinkDirectories",
                &config.worktree_symlink_directories,
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                if let Some(worktree) = root
                    .get_mut("worktree")
                    .and_then(|value| value.as_object_mut())
                {
                    worktree.remove("symlinkDirectories");
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "worktree.sparsePaths",
        get: |config| {
            Ok(serde_json::to_string(&config.project.worktree_sparse_paths)
                .unwrap_or_else(|_| "[]".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.worktree_sparse_paths = parse_string_array_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_worktree_string_array(root, "sparsePaths", &config.worktree_sparse_paths)?
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                if let Some(worktree) = root
                    .get_mut("worktree")
                    .and_then(|value| value.as_object_mut())
                {
                    worktree.remove("sparsePaths");
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "verbose",
        get: |config| {
            Ok(config
                .project
                .verbose
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.verbose = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(root, "verbose", config.verbose);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("verbose");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "preferredNotifChannel",
        get: |config| {
            Ok(config
                .project
                .preferred_notif_channel
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.preferred_notif_channel =
                    Some(parse_preferred_notif_channel_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(
                root,
                "preferredNotifChannel",
                &config.preferred_notif_channel,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("preferredNotifChannel");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "editorMode",
        get: |config| Ok(config.project.editor_mode.clone().unwrap_or_default()),
        set: Some(|config, key, value| {
            {
                config.editor_mode = Some(parse_editor_mode_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "editorMode", &config.editor_mode);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("editorMode");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "teammateMode",
        get: |config| Ok(config.project.teammate_mode.clone().unwrap_or_default()),
        set: Some(|config, key, value| {
            {
                config.teammate_mode = Some(parse_teammate_mode_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "teammateMode", &config.teammate_mode);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("teammateMode");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "theme",
        get: |config| Ok(config.project.theme.clone().unwrap_or_default()),
        set: Some(|config, key, value| {
            {
                config.theme = Some(parse_theme_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "theme", &config.theme);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("theme");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "fileSuggestion",
        get: |config| {
            Ok(config
                .project
                .file_suggestion
                .as_ref()
                .map(file_suggestion_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.file_suggestion = parse_file_suggestion_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(
                root,
                "fileSuggestion",
                config
                    .file_suggestion
                    .as_ref()
                    .map(|value| serde_json::to_value(value).unwrap_or(serde_json::Value::Null)),
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("fileSuggestion");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "voiceEnabled",
        get: |config| {
            Ok(config
                .project
                .voice_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.voice_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(root, "voiceEnabled", config.voice_enabled);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("voiceEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "remoteControlAtStartup",
        get: |config| {
            Ok(config
                .project
                .remote_control_at_startup
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.remote_control_at_startup =
                    parse_optional_bool_or_default_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "remoteControlAtStartup",
                config.remote_control_at_startup,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("remoteControlAtStartup");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "classifierPermissionsEnabled",
        get: |config| {
            Ok(config
                .project
                .classifier_permissions_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.classifier_permissions_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "classifierPermissionsEnabled",
                config.classifier_permissions_enabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("classifierPermissionsEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "minSleepDurationMs",
        get: |config| {
            Ok(config
                .project
                .min_sleep_duration_ms
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.min_sleep_duration_ms = Some(parse_u64_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_u64(root, "minSleepDurationMs", config.min_sleep_duration_ms)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("minSleepDurationMs");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "maxSleepDurationMs",
        get: |config| {
            Ok(config
                .project
                .max_sleep_duration_ms
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.max_sleep_duration_ms = Some(parse_i64_min_field(key, value, -1)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_i64(root, "maxSleepDurationMs", config.max_sleep_duration_ms)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("maxSleepDurationMs");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "promptSuggestionEnabled",
        get: |config| {
            Ok(config
                .project
                .prompt_suggestion_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.prompt_suggestion_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "promptSuggestionEnabled",
                config.prompt_suggestion_enabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("promptSuggestionEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "showClearContextOnPlanAccept",
        get: |config| {
            Ok(config
                .project
                .show_clear_context_on_plan_accept
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.show_clear_context_on_plan_accept = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "showClearContextOnPlanAccept",
                config.show_clear_context_on_plan_accept,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("showClearContextOnPlanAccept");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "channelsEnabled",
        get: |config| {
            Ok(config
                .project
                .channels_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.channels_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "channelsEnabled", config.channels_enabled)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("channelsEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "prefersReducedMotion",
        get: |config| {
            Ok(config
                .project
                .prefers_reduced_motion
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.prefers_reduced_motion = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "prefersReducedMotion", config.prefers_reduced_motion)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("prefersReducedMotion");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "showThinkingSummaries",
        get: |config| {
            Ok(config
                .project
                .show_thinking_summaries
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.show_thinking_summaries = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "showThinkingSummaries",
                config.show_thinking_summaries,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("showThinkingSummaries");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "assistant",
        get: |config| {
            Ok(config
                .project
                .assistant
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.assistant = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(root, "assistant", config.assistant);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("assistant");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "assistantName",
        get: |config| Ok(config.project.assistant_name.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.assistant_name = if value.trim().is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "assistantName", &config.assistant_name);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("assistantName");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "allowedChannelPlugins",
        get: |config| {
            Ok(config
                .project
                .allowed_channel_plugins
                .as_ref()
                .map(|items| serde_json::to_string(items).unwrap_or_default())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.allowed_channel_plugins = parse_allowed_channel_plugins_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(
                root,
                "allowedChannelPlugins",
                config
                    .allowed_channel_plugins
                    .as_ref()
                    .map(|items| serde_json::to_value(items).unwrap_or(serde_json::Value::Null)),
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("allowedChannelPlugins");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "defaultView",
        get: |config| Ok(config.project.default_view.clone().unwrap_or_default()),
        set: Some(|config, key, value| {
            {
                config.default_view = Some(parse_default_view_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "defaultView", &config.default_view);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("defaultView");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "taskCompleteNotifEnabled",
        get: |config| {
            Ok(config
                .project
                .task_complete_notif_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.task_complete_notif_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "taskCompleteNotifEnabled",
                config.task_complete_notif_enabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("taskCompleteNotifEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "inputNeededNotifEnabled",
        get: |config| {
            Ok(config
                .project
                .input_needed_notif_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.input_needed_notif_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "inputNeededNotifEnabled",
                config.input_needed_notif_enabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("inputNeededNotifEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "agentPushNotifEnabled",
        get: |config| {
            Ok(config
                .project
                .agent_push_notif_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.agent_push_notif_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "agentPushNotifEnabled",
                config.agent_push_notif_enabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("agentPushNotifEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "autoCompactEnabled",
        get: |config| {
            Ok(config
                .project
                .auto_compact_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.auto_compact_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "autoCompactEnabled", config.auto_compact_enabled)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("autoCompactEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "fileCheckpointingEnabled",
        get: |config| {
            Ok(config
                .project
                .file_checkpointing_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.file_checkpointing_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "fileCheckpointingEnabled",
                config.file_checkpointing_enabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("fileCheckpointingEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "terminalProgressBarEnabled",
        get: |config| {
            Ok(config
                .project
                .terminal_progress_bar_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.terminal_progress_bar_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "terminalProgressBarEnabled",
                config.terminal_progress_bar_enabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("terminalProgressBarEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "todoFeatureEnabled",
        get: |config| {
            Ok(config
                .project
                .todo_feature_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.todo_feature_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "todoFeatureEnabled", config.todo_feature_enabled)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("todoFeatureEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "showTurnDuration",
        get: |config| {
            Ok(config
                .project
                .show_turn_duration
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.show_turn_duration = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "showTurnDuration", config.show_turn_duration)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("showTurnDuration");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "autoMemoryEnabled",
        get: |config| {
            Ok(config
                .project
                .memory
                .auto_memory_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.memory.auto_memory_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "autoMemoryEnabled", config.memory.auto_memory_enabled)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("autoMemoryEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "enableAllProjectMcpServers",
        get: |config| {
            Ok(config
                .project
                .enable_all_project_mcp_servers
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.enable_all_project_mcp_servers = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "enableAllProjectMcpServers",
                config.enable_all_project_mcp_servers,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("enableAllProjectMcpServers");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "disabledMcpjsonServers",
        get: |config| {
            Ok(
                serde_json::to_string(&config.project.disabled_mcpjson_servers)
                    .unwrap_or_else(|_| "[]".to_string()),
            )
        },
        set: Some(|config, key, value| {
            {
                config.disabled_mcpjson_servers = parse_string_array_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_string_array(
                root,
                "disabledMcpjsonServers",
                &config.disabled_mcpjson_servers,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("disabledMcpjsonServers");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "allowedMcpServers",
        get: |config| {
            Ok(serde_json::to_string(&config.project.allowed_mcp_servers)
                .unwrap_or_else(|_| "[]".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.allowed_mcp_servers = parse_mcp_server_policy_entries_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "allowedMcpServers",
                serde_json::to_value(&config.allowed_mcp_servers)
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("allowedMcpServers");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "deniedMcpServers",
        get: |config| {
            Ok(serde_json::to_string(&config.project.denied_mcp_servers)
                .unwrap_or_else(|_| "[]".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.denied_mcp_servers = parse_mcp_server_policy_entries_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "deniedMcpServers",
                serde_json::to_value(&config.denied_mcp_servers).unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("deniedMcpServers");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "sshConfigs",
        get: |config| {
            Ok({
                serde_json::to_string(&config.project.ssh_configs)
                    .unwrap_or_else(|_| "[]".to_string())
            })
        },
        set: Some(|config, key, value| {
            {
                config.ssh_configs = parse_ssh_configs_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "sshConfigs",
                serde_json::to_value(&config.ssh_configs).unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("sshConfigs");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "extraKnownMarketplaces",
        get: |config| {
            Ok(
                serde_json::to_string(&config.project.extra_known_marketplaces)
                    .unwrap_or_else(|_| "{}".to_string()),
            )
        },
        set: Some(|config, key, value| {
            {
                config.extra_known_marketplaces =
                    parse_extra_known_marketplaces_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "extraKnownMarketplaces",
                serde_json::to_value(&config.extra_known_marketplaces)
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("extraKnownMarketplaces");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "strictKnownMarketplaces",
        get: |config| {
            Ok({
                serde_json::to_string(&config.project.strict_known_marketplaces)
                    .unwrap_or_else(|_| "[]".to_string())
            })
        },
        set: Some(|config, key, value| {
            {
                config.strict_known_marketplaces =
                    parse_marketplace_sources_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "strictKnownMarketplaces",
                serde_json::to_value(&config.strict_known_marketplaces)
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("strictKnownMarketplaces");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "blockedMarketplaces",
        get: |config| {
            Ok(serde_json::to_string(&config.project.blocked_marketplaces)
                .unwrap_or_else(|_| "[]".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.blocked_marketplaces = parse_marketplace_sources_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "blockedMarketplaces",
                serde_json::to_value(&config.blocked_marketplaces)
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("blockedMarketplaces");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "pluginConfigs",
        get: |config| {
            Ok(serde_json::to_string(&config.project.plugin_configs)
                .unwrap_or_else(|_| "{}".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.plugin_configs = parse_plugin_configs_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "pluginConfigs",
                serde_json::to_value(&config.plugin_configs).unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("pluginConfigs");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "enabledPlugins",
        get: |config| {
            Ok(serde_json::to_string(&config.project.enabled_plugins_raw)
                .unwrap_or_else(|_| "{}".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.enabled_plugins_raw = parse_enabled_plugins_config_field(key, value)?;
                config.enabled_plugins =
                    derive_enabled_plugins_config_list(&config.enabled_plugins_raw);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "enabledPlugins",
                serde_json::to_value(&config.enabled_plugins_raw)
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("enabledPlugins");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "memoryVector",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("memoryVector")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".into()))
        },
        set: Some(|config, key, value| {
            {
                let parsed: serde_json::Value =
                    serde_json::from_str(value).map_err(|_| ConfigError::InvalidField {
                        field: key.into(),
                        reason: "memoryVector requires JSON".into(),
                    })?;
                if !parsed.is_null() {
                    crate::memory_vector::parse(&parsed).map_err(|reason| {
                        ConfigError::InvalidField {
                            field: key.into(),
                            reason,
                        }
                    })?;
                }
                config.legacy_extra.insert(key.into(), parsed);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "memoryVector",
                config
                    .legacy_extra
                    .get("memoryVector")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("memoryVector");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "memoryEmbedding",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("memoryEmbedding")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".into()))
        },
        set: Some(|config, key, value| {
            {
                let parsed: serde_json::Value =
                    serde_json::from_str(value).map_err(|_| ConfigError::InvalidField {
                        field: key.into(),
                        reason: "memoryEmbedding requires JSON".into(),
                    })?;
                if !parsed.is_null() {
                    crate::memory_embedding::parse(&parsed).map_err(|reason| {
                        ConfigError::InvalidField {
                            field: key.into(),
                            reason,
                        }
                    })?;
                }
                config.legacy_extra.insert(key.into(), parsed);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "memoryEmbedding",
                config
                    .legacy_extra
                    .get("memoryEmbedding")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("memoryEmbedding");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "memoryMode",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("memoryMode")
                .and_then(|v| v.as_str())
                .unwrap_or("native")
                .to_string())
        },
        set: Some(|config, key, value| {
            {
                if !matches!(value, "native" | "memos") {
                    return Err(ConfigError::InvalidField {
                        field: key.into(),
                        reason: "memoryMode must be native or memos".into(),
                    });
                }
                config
                    .legacy_extra
                    .insert("memoryMode".into(), serde_json::Value::String(value.into()));
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "memoryMode",
                config
                    .legacy_extra
                    .get("memoryMode")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!("native")),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("memoryMode");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "memoryReader",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("memoryReader")
                .map(|value| value.to_string())
                .unwrap_or_else(|| "null".into()))
        },
        set: Some(|config, key, value| {
            {
                let raw: serde_json::Value =
                    serde_json::from_str(value).map_err(|_| ConfigError::InvalidField {
                        field: key.into(),
                        reason: "memoryReader requires JSON".into(),
                    })?;
                if !raw.is_null() {
                    crate::memos_reader_config::MemReaderConfigFactory::parse(
                        &raw,
                        &std::env::vars().collect(),
                    )
                    .map_err(|reason| ConfigError::InvalidField {
                        field: key.into(),
                        reason,
                    })?;
                }
                config.legacy_extra.insert(key.into(), raw);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "memoryReader",
                config
                    .legacy_extra
                    .get("memoryReader")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("memoryReader");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "memoryScheduler",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("memoryScheduler")
                .map(|value| value.to_string())
                .unwrap_or_else(|| "null".into()))
        },
        set: Some(|config, key, value| {
            {
                let raw: serde_json::Value =
                    serde_json::from_str(value).map_err(|_| ConfigError::InvalidField {
                        field: key.into(),
                        reason: "memoryScheduler must be a JSON object".into(),
                    })?;
                let parsed = crate::memory_scheduler::MemorySchedulerSettings::parse(&raw)
                    .map_err(|reason| ConfigError::InvalidField {
                        field: key.into(),
                        reason,
                    })?;
                config
                    .legacy_extra
                    .insert(key.into(), serde_json::to_value(parsed).unwrap());
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "memoryScheduler",
                config
                    .legacy_extra
                    .get("memoryScheduler")
                    .cloned()
                    .unwrap_or(serde_json::Value::Null),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("memoryScheduler");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "memoryPreferenceDedup",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("memoryPreferenceDedup")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                .to_string())
        },
        set: Some(|config, key, value| {
            {
                let parsed = value
                    .parse::<bool>()
                    .map_err(|_| ConfigError::InvalidField {
                        field: key.into(),
                        reason: "memoryPreferenceDedup must be true or false".into(),
                    })?;
                config.legacy_extra.insert(
                    "memoryPreferenceDedup".into(),
                    serde_json::Value::Bool(parsed),
                );
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "memoryPreferenceDedup",
                config
                    .legacy_extra
                    .get("memoryPreferenceDedup")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!(false)),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("memoryPreferenceDedup");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "memorySourcePreferences",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("memorySourcePreferences")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
                .to_string())
        },
        set: Some(|config, key, value| {
            {
                let parsed = value
                    .parse::<bool>()
                    .map_err(|_| ConfigError::InvalidField {
                        field: key.into(),
                        reason: "memorySourcePreferences must be true or false".into(),
                    })?;
                config.legacy_extra.insert(
                    "memorySourcePreferences".into(),
                    serde_json::Value::Bool(parsed),
                );
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "memorySourcePreferences",
                config
                    .legacy_extra
                    .get("memorySourcePreferences")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!(false)),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("memorySourcePreferences");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "runtimePreferences",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("runtimePreferences")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "{}".into()))
        },
        set: Some(|config, key, value| {
            {
                let parsed: serde_json::Value =
                    serde_json::from_str(value).map_err(|e| ConfigError::InvalidField {
                        field: key.into(),
                        reason: format!("invalid JSON: {e}"),
                    })?;
                crate::runtime_preferences::validate(&parsed).map_err(|reason| {
                    ConfigError::InvalidField {
                        field: key.into(),
                        reason,
                    }
                })?;
                config
                    .legacy_extra
                    .insert("runtimePreferences".into(), parsed);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "runtimePreferences",
                config
                    .legacy_extra
                    .get("runtimePreferences")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({})),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("runtimePreferences");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "disabledSkills",
        get: |config| {
            Ok(config
                .project
                .legacy_extra
                .get("disabledSkills")
                .map(|value| value.to_string())
                .unwrap_or_else(|| "[]".to_string()))
        },
        set: Some(|config, key, value| {
            {
                let parsed = parse_string_array_config_field(key, value)?;
                config.legacy_extra.insert(
                    "disabledSkills".to_string(),
                    serde_json::to_value(parsed).map_err(|error| ConfigError::InvalidField {
                        field: key.to_string(),
                        reason: error.to_string(),
                    })?,
                );
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_json_value(
                root,
                "disabledSkills",
                config
                    .legacy_extra
                    .get("disabledSkills")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!([])),
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("disabledSkills");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "autoMemoryDirectory",
        get: |config| {
            Ok(config
                .project
                .memory
                .auto_memory_directory
                .as_ref()
                .map(|value| value.to_string_lossy().to_string())
                .unwrap_or_default())
        },
        set: Some(|config, _key, value| {
            {
                config.memory.auto_memory_directory = if value.trim().is_empty() {
                    None
                } else {
                    Some(std::path::PathBuf::from(value))
                };
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                let value = config
                    .memory
                    .auto_memory_directory
                    .as_ref()
                    .map(|path| path.to_string_lossy().to_string());
                set_optional_root_string(root, "autoMemoryDirectory", &value);
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("autoMemoryDirectory");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "autoDreamEnabled",
        get: |config| {
            Ok(config
                .project
                .memory
                .auto_dream_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.memory.auto_dream_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "autoDreamEnabled", config.memory.auto_dream_enabled)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("autoDreamEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "skipWebFetchPreflight",
        get: |config| {
            Ok(config
                .project
                .skip_web_fetch_preflight
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.skip_web_fetch_preflight = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "skipWebFetchPreflight",
                config.skip_web_fetch_preflight,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("skipWebFetchPreflight");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "allowManagedPermissionRulesOnly",
        get: |config| {
            Ok(config
                .project
                .allow_managed_permission_rules_only
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.allow_managed_permission_rules_only = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "allowManagedPermissionRulesOnly",
                config.allow_managed_permission_rules_only,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("allowManagedPermissionRulesOnly");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "allowManagedMcpServersOnly",
        get: |config| {
            Ok(config
                .project
                .allow_managed_mcp_servers_only
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.allow_managed_mcp_servers_only = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "allowManagedMcpServersOnly",
                config.allow_managed_mcp_servers_only,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("allowManagedMcpServersOnly");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "strictPluginOnlyCustomization",
        get: |config| {
            Ok(config
                .project
                .strict_plugin_only_customization
                .as_ref()
                .map(strict_plugin_only_customization_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.strict_plugin_only_customization =
                    parse_strict_plugin_only_customization_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(
                root,
                "strictPluginOnlyCustomization",
                config
                    .strict_plugin_only_customization
                    .as_ref()
                    .map(strict_plugin_only_customization_to_json_value),
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("strictPluginOnlyCustomization");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "statusLine",
        get: |config| {
            Ok(config
                .project
                .status_line
                .as_ref()
                .map(status_line_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.status_line = parse_status_line_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(
                root,
                "statusLine",
                config
                    .status_line
                    .as_ref()
                    .map(|value| serde_json::to_value(value).unwrap_or(serde_json::Value::Null)),
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("statusLine");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "disableAllHooks",
        get: |config| {
            Ok(config
                .project
                .disable_all_hooks
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.disable_all_hooks = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "disableAllHooks", config.disable_all_hooks)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("disableAllHooks");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "defaultShell",
        get: |config| Ok(config.project.default_shell.clone().unwrap_or_default()),
        set: Some(|config, key, value| {
            {
                config.default_shell = Some(parse_default_shell_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "defaultShell", &config.default_shell);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("defaultShell");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "allowManagedHooksOnly",
        get: |config| {
            Ok(config
                .project
                .allow_managed_hooks_only
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.allow_managed_hooks_only = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "allowManagedHooksOnly",
                config.allow_managed_hooks_only,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("allowManagedHooksOnly");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "allowedHttpHookUrls",
        get: |config| {
            Ok(
                serde_json::to_string(&config.project.allowed_http_hook_urls)
                    .unwrap_or_else(|_| "[]".to_string()),
            )
        },
        set: Some(|config, key, value| {
            {
                config.allowed_http_hook_urls = parse_string_array_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_root_string_array(root, "allowedHttpHookUrls", &config.allowed_http_hook_urls)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("allowedHttpHookUrls");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "httpHookAllowedEnvVars",
        get: |config| {
            Ok({
                serde_json::to_string(&config.project.http_hook_allowed_env_vars)
                    .unwrap_or_else(|_| "[]".to_string())
            })
        },
        set: Some(|config, key, value| {
            {
                config.http_hook_allowed_env_vars = parse_string_array_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_string_array(
                root,
                "httpHookAllowedEnvVars",
                &config.http_hook_allowed_env_vars,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("httpHookAllowedEnvVars");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "respectGitignore",
        get: |config| {
            Ok(config
                .project
                .respect_gitignore
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.respect_gitignore = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "respectGitignore", config.respect_gitignore)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("respectGitignore");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "attribution",
        get: |config| {
            Ok(config
                .project
                .attribution
                .as_ref()
                .map(attribution_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.attribution = parse_attribution_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(
                root,
                "attribution",
                config
                    .attribution
                    .as_ref()
                    .map(|value| serde_json::to_value(value).unwrap_or(serde_json::Value::Null)),
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("attribution");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "includeCoAuthoredBy",
        get: |config| {
            Ok(config
                .project
                .include_co_authored_by
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.include_co_authored_by = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "includeCoAuthoredBy", config.include_co_authored_by)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("includeCoAuthoredBy");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "includeGitInstructions",
        get: |config| {
            Ok(config
                .project
                .include_git_instructions
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.include_git_instructions = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "includeGitInstructions",
                config.include_git_instructions,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("includeGitInstructions");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "availableModels",
        get: |config| {
            Ok(serde_json::to_string(
                config
                    .project
                    .available_models
                    .as_ref()
                    .unwrap_or(&Vec::new()),
            )
            .unwrap_or_else(|_| "[]".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.available_models = Some(parse_string_array_config_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(available_models) = &config.available_models {
                    set_root_string_array(root, "availableModels", available_models);
                } else {
                    root.remove("availableModels");
                }
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("availableModels");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "modelOverrides",
        get: |config| {
            Ok(serde_json::to_string(&config.project.model_overrides)
                .unwrap_or_else(|_| "{}".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.model_overrides = parse_string_map_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_root_string_map(root, "modelOverrides", &config.model_overrides);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("modelOverrides");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "forceLoginMethod",
        get: |config| {
            Ok(config
                .project
                .force_login_method
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.force_login_method = Some(parse_force_login_method_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "forceLoginMethod", &config.force_login_method)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("forceLoginMethod");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "spinnerTipsEnabled",
        get: |config| {
            Ok(config
                .project
                .spinner_tips_enabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.spinner_tips_enabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_bool(root, "spinnerTipsEnabled", config.spinner_tips_enabled)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("spinnerTipsEnabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "spinnerVerbs",
        get: |config| {
            Ok(config
                .project
                .spinner_verbs
                .as_ref()
                .map(spinner_verbs_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.spinner_verbs = parse_spinner_verbs_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(
                root,
                "spinnerVerbs",
                config
                    .spinner_verbs
                    .as_ref()
                    .map(|value| serde_json::to_value(value).unwrap_or(serde_json::Value::Null)),
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("spinnerVerbs");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "spinnerTipsOverride",
        get: |config| {
            Ok(config
                .project
                .spinner_tips_override
                .as_ref()
                .map(spinner_tips_override_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.spinner_tips_override =
                    parse_spinner_tips_override_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_json_value(
                root,
                "spinnerTipsOverride",
                config
                    .spinner_tips_override
                    .as_ref()
                    .map(|value| serde_json::to_value(value).unwrap_or(serde_json::Value::Null)),
            )?;
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("spinnerTipsOverride");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "syntaxHighlightingDisabled",
        get: |config| {
            Ok(config
                .project
                .syntax_highlighting_disabled
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.syntax_highlighting_disabled = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "syntaxHighlightingDisabled",
                config.syntax_highlighting_disabled,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("syntaxHighlightingDisabled");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "terminalTitleFromRename",
        get: |config| {
            Ok(config
                .project
                .terminal_title_from_rename
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.terminal_title_from_rename = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "terminalTitleFromRename",
                config.terminal_title_from_rename,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("terminalTitleFromRename");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "effortLevel",
        get: |config| Ok(config.project.effort_level.clone().unwrap_or_default()),
        set: Some(|config, key, value| {
            {
                config.effort_level = Some(parse_effort_level_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(root, "effortLevel", &config.effort_level);
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("effortLevel");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "forceLoginOrgUUID",
        get: |config| {
            Ok(config
                .project
                .force_login_org_uuid
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, _key, value| {
            {
                config.force_login_org_uuid = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "forceLoginOrgUUID", &config.force_login_org_uuid)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("forceLoginOrgUUID");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "otelHeadersHelper",
        get: |config| {
            Ok(config
                .project
                .otel_headers_helper
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, _key, value| {
            {
                config.otel_headers_helper = parse_optional_nonempty_string_config_field(value);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "otelHeadersHelper", &config.otel_headers_helper)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("otelHeadersHelper");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "feedbackSurveyRate",
        get: |config| {
            Ok(config
                .project
                .feedback_survey_rate
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.feedback_survey_rate = Some(parse_f64_range_field(key, value, 0.0, 1.0)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(value) = config.feedback_survey_rate
                    && let Some(number) = serde_json::Number::from_f64(value)
                {
                    root.insert(
                        "feedbackSurveyRate".to_string(),
                        serde_json::Value::Number(number),
                    );
                } else {
                    root.remove("feedbackSurveyRate");
                }
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("feedbackSurveyRate");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "companyAnnouncements",
        get: |config| {
            Ok(serde_json::to_string(&config.project.company_announcements)
                .unwrap_or_else(|_| "[]".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.company_announcements = parse_string_array_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_root_string_array(root, "companyAnnouncements", &config.company_announcements)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("companyAnnouncements");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "autoUpdatesChannel",
        get: |config| {
            Ok(config
                .project
                .auto_updates_channel
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.auto_updates_channel = Some(parse_auto_updates_channel_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "autoUpdatesChannel", &config.auto_updates_channel)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("autoUpdatesChannel");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "disableDeepLinkRegistration",
        get: |config| {
            Ok(config
                .project
                .disable_deep_link_registration
                .clone()
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.disable_deep_link_registration =
                    Some(parse_disable_deep_link_registration_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_string(
                root,
                "disableDeepLinkRegistration",
                &config.disable_deep_link_registration,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("disableDeepLinkRegistration");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "poemaiMdExcludes",
        get: |config| {
            Ok(serde_json::to_string(&config.project.poemai_md_excludes)
                .unwrap_or_else(|_| "[]".to_string()))
        },
        set: Some(|config, key, value| {
            {
                config.poemai_md_excludes = parse_string_array_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_root_string_array(root, "poemaiMdExcludes", &config.poemai_md_excludes)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("poemaiMdExcludes");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "cleanupPeriodDays",
        get: |config| {
            Ok(config
                .project
                .cleanup_period_days
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.cleanup_period_days = Some(parse_u64_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(value) = config.cleanup_period_days {
                    root.insert(
                        "cleanupPeriodDays".to_string(),
                        serde_json::Value::Number(serde_json::Number::from(value)),
                    );
                } else {
                    root.remove("cleanupPeriodDays");
                }
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("cleanupPeriodDays");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "disableAutoMode",
        get: |config| Ok(config.project.disable_auto_mode.clone().unwrap_or_default()),
        set: Some(|config, _key, value| {
            {
                config.disable_auto_mode = if value.trim().is_empty() {
                    None
                } else {
                    Some(value.to_string())
                };
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                set_optional_root_string(root, "disableAutoMode", &config.disable_auto_mode)
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("disableAutoMode");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "skipDangerousModePermissionPrompt",
        get: |config| {
            Ok(config
                .project
                .skip_dangerous_mode_permission_prompt
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.skip_dangerous_mode_permission_prompt = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "skipDangerousModePermissionPrompt",
                config.skip_dangerous_mode_permission_prompt,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("skipDangerousModePermissionPrompt");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "skipAutoPermissionPrompt",
        get: |config| {
            Ok(config
                .project
                .skip_auto_permission_prompt
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.skip_auto_permission_prompt = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "skipAutoPermissionPrompt",
                config.skip_auto_permission_prompt,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("skipAutoPermissionPrompt");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "useAutoModeDuringPlan",
        get: |config| {
            Ok(config
                .project
                .use_auto_mode_during_plan
                .map(|value| value.to_string())
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.use_auto_mode_during_plan = Some(parse_bool_field(key, value)?);
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            set_optional_root_bool(
                root,
                "useAutoModeDuringPlan",
                config.use_auto_mode_during_plan,
            );
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("useAutoModeDuringPlan");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "autoMode",
        get: |config| {
            Ok(config
                .project
                .auto_mode
                .as_ref()
                .map(auto_mode_prompt_config_to_json_string)
                .transpose()?
                .unwrap_or_default())
        },
        set: Some(|config, key, value| {
            {
                config.auto_mode = parse_auto_mode_prompt_config_field(key, value)?;
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                if let Some(auto_mode) = &config.auto_mode {
                    root.insert(
                        "autoMode".to_string(),
                        serde_json::to_value(auto_mode).map_err(|error| {
                            ConfigError::InvalidField {
                                field: "autoMode".to_string(),
                                reason: t_with_params(
                                    "config.autoModeJsonSerializeFailed",
                                    &[("error", &error.to_string())],
                                ),
                            }
                        })?,
                    );
                } else {
                    root.remove("autoMode");
                }
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("autoMode");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "permission_mode",
        get: |config| Ok(config.permission_mode.clone()),
        set: Some(|config, _key, value| {
            {
                config.permission_mode = value.to_string();
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                root.insert(
                    "permissionMode".to_string(),
                    serde_json::Value::String(config.permission_mode.clone()),
                );
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("permissionMode");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "permissions.defaultMode",
        get: |config| Ok(config.permission_mode.clone()),
        set: Some(|config, _key, value| {
            {
                config.permission_mode = value.to_string();
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                permissions_object_mut(root)?.insert(
                    "defaultMode".to_string(),
                    serde_json::Value::String(config.permission_mode.clone()),
                );
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                if let Some(permissions) =
                    root.get_mut("permissions").and_then(|v| v.as_object_mut())
                {
                    permissions.remove("defaultMode");
                }
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "ui_mode",
        get: |config| Ok(config.ui_mode.clone()),
        set: Some(|config, _key, value| {
            {
                config.ui_mode = value.to_string();
            };
            Ok(())
        }),
        write: Some(|root, config, _normalized_key| {
            {
                root.insert(
                    "uiMode".to_string(),
                    serde_json::Value::String(config.ui_mode.clone()),
                );
            };
            Ok(())
        }),
        reset: Some(|root, _normalized_key| {
            {
                root.remove("uiMode");
            };
            Ok(())
        }),
    },
    ConfigKey {
        name: "provider",
        get: |config| Ok(config.provider.clone()),
        set: None,
        write: None,
        reset: None,
    },
    ConfigKey {
        name: "permissions.allow",
        get: |config| Ok(config.project.permissions.allow.join(",")),
        set: None,
        write: None,
        reset: None,
    },
    ConfigKey {
        name: "permissions.deny",
        get: |config| Ok(config.project.permissions.deny.join(",")),
        set: None,
        write: None,
        reset: None,
    },
    ConfigKey {
        name: "permissions.ask",
        get: |config| Ok(config.project.permissions.ask.join(",")),
        set: None,
        write: None,
        reset: None,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_unique_and_writable_keys_have_complete_operations() {
        let mut seen = std::collections::BTreeSet::new();
        for key in CONFIG_KEYS {
            assert!(seen.insert(key.name), "duplicate config key: {}", key.name);
            assert_eq!(key.set.is_some(), key.write.is_some(), "{}", key.name);
            assert_eq!(key.set.is_some(), key.reset.is_some(), "{}", key.name);
        }
    }
}
