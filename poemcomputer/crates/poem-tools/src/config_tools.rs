//! 配置管理工具。
//!
//! 提供配置的读取、写入、列表和删除功能。

use crate::{Tool, ToolContextModifiers, ToolError, ToolExecution, ToolProgress};
use poem_i18n::{t, t_with_params};
use poem_protocol::{ToolResult, ToolUse};
use poem_session::atomic_write_text;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// 配置存储。
///
/// 使用内存 BTreeMap 存储配置，支持文件持久化。
#[derive(Debug, Clone)]
pub struct ConfigStore {
    /// 内存配置。
    data: BTreeMap<String, String>,
    /// 配置文件路径。
    path: Option<PathBuf>,
}

impl ConfigStore {
    /// 创建空配置存储。
    pub fn new() -> Self {
        Self {
            data: BTreeMap::new(),
            path: None,
        }
    }

    /// 从文件加载配置。
    pub fn from_file(path: PathBuf) -> Self {
        let data = if path.is_file() {
            std::fs::read_to_string(&path)
                .ok()
                .and_then(|content| serde_json::from_str(&content).ok())
                .unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        Self {
            data,
            path: Some(path),
        }
    }

    /// 获取配置值。
    pub fn get(&self, key: &str) -> Option<&String> {
        self.data.get(key)
    }

    /// 设置配置值。
    pub fn set(&mut self, key: String, value: String) {
        self.data.insert(key, value);
    }

    /// 删除配置值。
    pub fn delete(&mut self, key: &str) -> bool {
        self.data.remove(key).is_some()
    }

    /// 列出所有配置。
    pub fn list(&self) -> &BTreeMap<String, String> {
        &self.data
    }

    /// 持久化到文件。
    pub fn persist(&self) -> Result<(), String> {
        if let Some(path) = &self.path {
            let json = serde_json::to_string_pretty(&self.data).map_err(|e| {
                t_with_params("config.serializeFailed", &[("error", &e.to_string())])
            })?;
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    t_with_params("config.createDirFailed", &[("error", &e.to_string())])
                })?;
            }
            atomic_write_text(path, &json).map_err(|e| {
                t_with_params("config.writeFileFailed", &[("error", &e.to_string())])
            })?;
        }
        Ok(())
    }
}

impl Default for ConfigStore {
    fn default() -> Self {
        Self::new()
    }
}

/// 全局配置存储。
static GLOBAL_CONFIG: std::sync::OnceLock<Arc<Mutex<ConfigStore>>> = std::sync::OnceLock::new();

fn global_config() -> &'static Arc<Mutex<ConfigStore>> {
    GLOBAL_CONFIG.get_or_init(|| {
        let config_path = poem_config::cache_migration::credentials_directory().join("config.json");
        Arc::new(Mutex::new(ConfigStore::from_file(config_path)))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigValueType {
    Boolean,
    String,
}

#[derive(Debug, Clone)]
struct SupportedSetting {
    key: &'static str,
    value_type: ConfigValueType,
    options: &'static [&'static str],
}

const THEME_OPTIONS: &[&str] = &[
    "auto",
    "dark",
    "light",
    "light-daltonized",
    "dark-daltonized",
    "light-ansi",
    "dark-ansi",
];
const EDITOR_MODE_OPTIONS: &[&str] = &["normal", "vim"];
const NOTIFICATION_OPTIONS: &[&str] = &[
    "auto",
    "iterm2",
    "iterm2_with_bell",
    "terminal_bell",
    "kitty",
    "ghostty",
    "notifications_disabled",
];
const PERMISSION_MODE_OPTIONS: &[&str] = &["default", "plan", "acceptEdits", "dontAsk", "auto"];
const TEAMMATE_MODE_OPTIONS: &[&str] = &["auto", "tmux", "in-process"];
const MODEL_OPTIONS: &[&str] = &[
    "sonnet",
    "opus",
    "haiku",
    "best",
    "sonnet[1m]",
    "opus[1m]",
    "opusplan",
];

const SUPPORTED_SETTINGS: &[SupportedSetting] = &[
    SupportedSetting {
        key: "theme",
        value_type: ConfigValueType::String,
        options: THEME_OPTIONS,
    },
    SupportedSetting {
        key: "editorMode",
        value_type: ConfigValueType::String,
        options: EDITOR_MODE_OPTIONS,
    },
    SupportedSetting {
        key: "verbose",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "preferredNotifChannel",
        value_type: ConfigValueType::String,
        options: NOTIFICATION_OPTIONS,
    },
    SupportedSetting {
        key: "autoCompactEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "autoMemoryEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "autoDreamEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "fileCheckpointingEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "showTurnDuration",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "terminalProgressBarEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "todoFeatureEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "model",
        value_type: ConfigValueType::String,
        options: MODEL_OPTIONS,
    },
    SupportedSetting {
        key: "alwaysThinkingEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "permissions.defaultMode",
        value_type: ConfigValueType::String,
        options: PERMISSION_MODE_OPTIONS,
    },
    SupportedSetting {
        key: "language",
        value_type: ConfigValueType::String,
        options: &[],
    },
    SupportedSetting {
        key: "teammateMode",
        value_type: ConfigValueType::String,
        options: TEAMMATE_MODE_OPTIONS,
    },
    SupportedSetting {
        key: "classifierPermissionsEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "voiceEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "remoteControlAtStartup",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "taskCompleteNotifEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "inputNeededNotifEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
    SupportedSetting {
        key: "agentPushNotifEnabled",
        value_type: ConfigValueType::Boolean,
        options: &[],
    },
];

fn supported_setting(key: &str) -> Option<&'static SupportedSetting> {
    SUPPORTED_SETTINGS.iter().find(|setting| setting.key == key)
}

fn parse_config_input(input_json: &str) -> Result<(String, Option<Value>), ToolError> {
    let value = serde_json::from_str::<Value>(input_json).map_err(|e| ToolError::InvalidInput {
        reason: t_with_params("config.inputNotValidJson", &[("error", &e.to_string())]),
    })?;
    let Some(object) = value.as_object() else {
        return Err(ToolError::InvalidInput {
            reason: t("config.inputMustBeJsonObject"),
        });
    };
    for key in object.keys() {
        if key != "setting" && key != "value" {
            return Err(ToolError::InvalidInput {
                reason: t_with_params("config.unsupportedField", &[("key", key)]),
            });
        }
    }
    let Some(setting) = object.get("setting").and_then(Value::as_str) else {
        return Err(ToolError::InvalidInput {
            reason: t("config.missingSetting"),
        });
    };
    Ok((setting.to_string(), object.get("value").cloned()))
}

fn normalize_config_value(setting: &SupportedSetting, value: Value) -> Result<Value, String> {
    let normalized = match setting.value_type {
        ConfigValueType::Boolean => match value {
            Value::Bool(value) => Value::Bool(value),
            Value::String(value) if value.trim().eq_ignore_ascii_case("true") => Value::Bool(true),
            Value::String(value) if value.trim().eq_ignore_ascii_case("false") => {
                Value::Bool(false)
            }
            _ => return Err(format!("{} requires true or false.", setting.key)),
        },
        ConfigValueType::String => match value {
            Value::String(value) => Value::String(value),
            Value::Bool(value) => Value::String(value.to_string()),
            Value::Number(value) => Value::String(value.to_string()),
            _ => {
                return Err(format!(
                    "{} requires a string, boolean, or number value.",
                    setting.key
                ));
            }
        },
    };
    if !setting.options.is_empty() {
        let comparable = normalized
            .as_str()
            .map(ToString::to_string)
            .unwrap_or_else(|| normalized.to_string());
        if !setting.options.contains(&comparable.as_str()) {
            return Err(format!(
                "Invalid value \"{}\". Options: {}",
                comparable,
                setting.options.join(", ")
            ));
        }
    }
    Ok(normalized)
}

fn value_to_store_string(value: &Value) -> String {
    match value {
        Value::String(value) => value.clone(),
        Value::Bool(value) => value.to_string(),
        Value::Number(value) => value.to_string(),
        _ => value.to_string(),
    }
}

fn store_string_to_value(setting: &SupportedSetting, value: &str) -> Value {
    match setting.value_type {
        ConfigValueType::Boolean => Value::Bool(value == "true"),
        ConfigValueType::String => Value::String(value.to_string()),
    }
}

/// 配置管理工具。
///
/// 对齐 TS ConfigTool，使用 setting/value 获取或设置受支持配置项。
#[derive(Debug, Clone, Default)]
pub struct ConfigTool {
    #[cfg(test)]
    store: Option<Arc<Mutex<ConfigStore>>>,
}

impl ConfigTool {
    fn store(&self) -> Arc<Mutex<ConfigStore>> {
        #[cfg(test)]
        if let Some(store) = &self.store {
            return store.clone();
        }
        global_config().clone()
    }

    #[cfg(test)]
    pub(crate) fn with_store(store: ConfigStore) -> Self {
        Self {
            store: Some(Arc::new(Mutex::new(store))),
        }
    }
}

impl Tool for ConfigTool {
    fn name(&self) -> &'static str {
        "Config"
    }
    fn description(&self) -> &'static str {
        "Get or set Poem Code configuration settings."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "setting": {
                    "type": "string",
                    "description": "The setting key (e.g., \"theme\", \"model\", \"permissions.defaultMode\")"
                },
                "value": {
                    "description": "The new value. Omit to get current value.",
                    "anyOf": [
                        {"type": "string"},
                        {"type": "boolean"},
                        {"type": "number"}
                    ]
                }
            },
            "required": ["setting"]
        })
    }
    fn is_read_only(&self, tool_use: &ToolUse) -> bool {
        serde_json::from_str::<Value>(&tool_use.input_json)
            .ok()
            .and_then(|value| value.get("value").cloned())
            .is_none()
    }

    fn execute(&self, tool_use: &ToolUse) -> Result<ToolExecution, ToolError> {
        let (setting_key, input_value) = parse_config_input(&tool_use.input_json)?;
        let Some(setting) = supported_setting(&setting_key) else {
            let error = format!("Unknown setting: \"{setting_key}\"");
            let output = serde_json::json!({
                "success": false,
                "error": error
            });
            return Ok(ToolExecution {
                result: ToolResult::new(tool_use.id.clone(), output.to_string(), true),
                progress: vec![ToolProgress::new(tool_use.id.clone(), "config:completed")],
                model_messages: Vec::new(),
                context_modifiers: ToolContextModifiers::default(),
            });
        };

        let store = self.store();
        let mut store = store.lock().map_err(|_| ToolError::InvalidInput {
            reason: t("config.storeLockFailed"),
        })?;

        let result = if let Some(input_value) = input_value {
            if setting_key == "remoteControlAtStartup"
                && input_value
                    .as_str()
                    .map(|value| value.trim().eq_ignore_ascii_case("default"))
                    .unwrap_or(false)
            {
                store.delete(&setting_key);
                store.persist().map_err(|e| ToolError::InvalidInput {
                    reason: t_with_params("config.persistFailed", &[("error", &e.to_string())]),
                })?;
                serde_json::json!({
                    "success": true,
                    "operation": "set",
                    "setting": setting_key,
                    "value": Value::Null
                })
            } else {
                let previous_value = store
                    .get(&setting_key)
                    .map(|value| store_string_to_value(setting, value));
                match normalize_config_value(setting, input_value) {
                    Ok(final_value) => {
                        store.set(setting_key.clone(), value_to_store_string(&final_value));
                        store.persist().map_err(|e| ToolError::InvalidInput {
                            reason: t_with_params(
                                "config.persistFailed",
                                &[("error", &e.to_string())],
                            ),
                        })?;
                        serde_json::json!({
                            "success": true,
                            "operation": "set",
                            "setting": setting_key,
                            "previousValue": previous_value,
                            "newValue": final_value
                        })
                    }
                    Err(error) => serde_json::json!({
                        "success": false,
                        "operation": "set",
                        "setting": setting_key,
                        "error": error
                    }),
                }
            }
        } else {
            let mut output = serde_json::json!({
                "success": true,
                "operation": "get",
                "setting": setting_key
            });
            if let Some(value) = store
                .get(&setting_key)
                .map(|value| store_string_to_value(setting, value))
            {
                output["value"] = value;
            }
            output
        };

        let is_error = !result["success"].as_bool().unwrap_or(false);
        Ok(ToolExecution {
            result: ToolResult::new(tool_use.id.clone(), result.to_string(), is_error),
            progress: vec![ToolProgress::new(tool_use.id.clone(), "config:completed")],
            model_messages: Vec::new(),
            context_modifiers: ToolContextModifiers::default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::ToolUseId;

    fn make_tool_use(input: &str) -> ToolUse {
        ToolUse::new(ToolUseId::new("tool-config").unwrap(), "Config", input).unwrap()
    }

    #[test]
    fn config_list_empty() {
        // 使用独立的 store 避免全局状态污染
        let store = ConfigStore::new();
        assert!(store.list().is_empty());
    }

    #[test]
    fn config_set_and_get() {
        let mut store = ConfigStore::new();
        store.set("theme".to_string(), "dark".to_string());
        assert_eq!(store.get("theme"), Some(&"dark".to_string()));
    }

    #[test]
    fn config_delete() {
        let mut store = ConfigStore::new();
        store.set("key".to_string(), "value".to_string());
        assert!(store.delete("key"));
        assert!(!store.delete("key"));
        assert_eq!(store.get("key"), None);
    }

    #[test]
    fn config_store_persist_writes_atomically_without_temp_leftover() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut store = ConfigStore::from_file(path.clone());
        store.set("theme".to_string(), "dark".to_string());
        store.persist().unwrap();

        let source = std::fs::read_to_string(&path).unwrap();
        assert!(source.contains(r#""theme": "dark""#));
        let leftovers = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn config_tool_schema_matches_ts_shape() {
        let tool = ConfigTool::with_store(ConfigStore::new());
        let schema = tool.input_schema();
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["required"][0], "setting");
        assert_eq!(schema["properties"]["setting"]["type"], "string");
        assert_eq!(schema["properties"]["value"]["anyOf"][0]["type"], "string");
        assert_eq!(schema["properties"]["value"]["anyOf"][1]["type"], "boolean");
        assert_eq!(schema["properties"]["value"]["anyOf"][2]["type"], "number");
    }

    #[test]
    fn config_tool_get_and_set_return_structured_output() {
        let tool = ConfigTool::with_store(ConfigStore::new());
        let set = tool
            .execute(&make_tool_use(r#"{"setting":"theme","value":"dark"}"#))
            .unwrap();
        let set_json: Value = serde_json::from_str(&set.result.content).unwrap();
        assert_eq!(set_json["success"], true);
        assert_eq!(set_json["operation"], "set");
        assert_eq!(set_json["setting"], "theme");
        assert_eq!(set_json["newValue"], "dark");

        let get = tool
            .execute(&make_tool_use(r#"{"setting":"theme"}"#))
            .unwrap();
        let get_json: Value = serde_json::from_str(&get.result.content).unwrap();
        assert_eq!(get_json["success"], true);
        assert_eq!(get_json["operation"], "get");
        assert_eq!(get_json["setting"], "theme");
        assert_eq!(get_json["value"], "dark");

        let missing = tool
            .execute(&make_tool_use(r#"{"setting":"model"}"#))
            .unwrap();
        let missing_json: Value = serde_json::from_str(&missing.result.content).unwrap();
        assert_eq!(missing_json["success"], true);
        assert_eq!(missing_json["operation"], "get");
        assert_eq!(missing_json["setting"], "model");
        assert!(missing_json.get("value").is_none());
    }

    #[test]
    fn config_tool_coerces_boolean_strings_and_marks_read_only() {
        let tool = ConfigTool::with_store(ConfigStore::new());
        assert!(tool.is_read_only(&make_tool_use(r#"{"setting":"verbose"}"#)));
        assert!(!tool.is_read_only(&make_tool_use(r#"{"setting":"verbose","value":"true"}"#)));

        let result = tool
            .execute(&make_tool_use(r#"{"setting":"verbose","value":"true"}"#))
            .unwrap();
        let json: Value = serde_json::from_str(&result.result.content).unwrap();
        assert_eq!(json["success"], true);
        assert_eq!(json["newValue"], true);
    }

    #[test]
    fn config_tool_returns_error_for_unknown_setting_and_invalid_options() {
        let tool = ConfigTool::with_store(ConfigStore::new());
        let unknown = tool
            .execute(&make_tool_use(r#"{"setting":"not.real"}"#))
            .unwrap();
        assert!(unknown.result.is_error);
        let unknown_json: Value = serde_json::from_str(&unknown.result.content).unwrap();
        assert_eq!(unknown_json["success"], false);
        assert_eq!(unknown_json["error"], "Unknown setting: \"not.real\"");

        let invalid = tool
            .execute(&make_tool_use(
                r#"{"setting":"permissions.defaultMode","value":"root"}"#,
            ))
            .unwrap();
        assert!(invalid.result.is_error);
        let invalid_json: Value = serde_json::from_str(&invalid.result.content).unwrap();
        assert_eq!(invalid_json["success"], false);
        assert!(
            invalid_json["error"]
                .as_str()
                .unwrap()
                .contains("Options: default, plan, acceptEdits, dontAsk, auto")
        );
    }

    #[test]
    fn config_tool_static_options_match_ts_supported_settings() {
        let tool = ConfigTool::with_store(ConfigStore::new());
        for input in [
            r#"{"setting":"theme","value":"auto"}"#,
            r#"{"setting":"theme","value":"dark-ansi"}"#,
            r#"{"setting":"theme","value":"light-daltonized"}"#,
            r#"{"setting":"editorMode","value":"normal"}"#,
            r#"{"setting":"model","value":"sonnet"}"#,
            r#"{"setting":"model","value":"opus"}"#,
            r#"{"setting":"model","value":"haiku"}"#,
            r#"{"setting":"model","value":"best"}"#,
            r#"{"setting":"model","value":"sonnet[1m]"}"#,
            r#"{"setting":"model","value":"opus[1m]"}"#,
            r#"{"setting":"model","value":"opusplan"}"#,
            r#"{"setting":"preferredNotifChannel","value":"iterm2_with_bell"}"#,
            r#"{"setting":"preferredNotifChannel","value":"kitty"}"#,
            r#"{"setting":"preferredNotifChannel","value":"ghostty"}"#,
            r#"{"setting":"preferredNotifChannel","value":"notifications_disabled"}"#,
            r#"{"setting":"permissions.defaultMode","value":"auto"}"#,
        ] {
            let result = tool.execute(&make_tool_use(input)).unwrap();
            let json: Value = serde_json::from_str(&result.result.content).unwrap();
            assert_eq!(json["success"], true, "input should be accepted: {input}");
        }

        for input in [
            r#"{"setting":"editorMode","value":"default"}"#,
            r#"{"setting":"editorMode","value":"emacs"}"#,
            r#"{"setting":"model","value":"default"}"#,
            r#"{"setting":"preferredNotifChannel","value":"system"}"#,
        ] {
            let result = tool.execute(&make_tool_use(input)).unwrap();
            let json: Value = serde_json::from_str(&result.result.content).unwrap();
            assert_eq!(json["success"], false, "input should be rejected: {input}");
        }
    }

    #[test]
    fn config_tool_supports_ts_feature_gated_boolean_settings_data_plane() {
        let tool = ConfigTool::with_store(ConfigStore::new());
        for setting in [
            "classifierPermissionsEnabled",
            "voiceEnabled",
            "remoteControlAtStartup",
            "taskCompleteNotifEnabled",
            "inputNeededNotifEnabled",
            "agentPushNotifEnabled",
        ] {
            let set_input = format!(r#"{{"setting":"{setting}","value":"true"}}"#);
            let set = tool.execute(&make_tool_use(&set_input)).unwrap();
            let set_json: Value = serde_json::from_str(&set.result.content).unwrap();
            assert_eq!(
                set_json["success"], true,
                "setting should be accepted: {setting}"
            );
            assert_eq!(set_json["operation"], "set");
            assert_eq!(set_json["setting"], setting);
            assert_eq!(set_json["newValue"], true);

            let get_input = format!(r#"{{"setting":"{setting}"}}"#);
            let get = tool.execute(&make_tool_use(&get_input)).unwrap();
            let get_json: Value = serde_json::from_str(&get.result.content).unwrap();
            assert_eq!(get_json["success"], true);
            assert_eq!(get_json["operation"], "get");
            assert_eq!(get_json["setting"], setting);
            assert_eq!(get_json["value"], true);

            let invalid_input = format!(r#"{{"setting":"{setting}","value":"yes"}}"#);
            let invalid = tool.execute(&make_tool_use(&invalid_input)).unwrap();
            let invalid_json: Value = serde_json::from_str(&invalid.result.content).unwrap();
            assert_eq!(invalid_json["success"], false);
            assert_eq!(
                invalid_json["error"],
                format!("{setting} requires true or false.")
            );
        }
    }

    #[test]
    fn config_tool_remote_control_startup_accepts_default_unset_like_ts() {
        let tool = ConfigTool::with_store(ConfigStore::new());

        let set = tool
            .execute(&make_tool_use(
                r#"{"setting":"remoteControlAtStartup","value":"true"}"#,
            ))
            .unwrap();
        let set_json: Value = serde_json::from_str(&set.result.content).unwrap();
        assert_eq!(set_json["success"], true);
        assert_eq!(set_json["newValue"], true);

        let reset = tool
            .execute(&make_tool_use(
                r#"{"setting":"remoteControlAtStartup","value":"default"}"#,
            ))
            .unwrap();
        let reset_json: Value = serde_json::from_str(&reset.result.content).unwrap();
        assert_eq!(reset_json["success"], true);
        assert_eq!(reset_json["operation"], "set");
        assert_eq!(reset_json["setting"], "remoteControlAtStartup");
        assert!(reset_json["value"].is_null());

        let get = tool
            .execute(&make_tool_use(r#"{"setting":"remoteControlAtStartup"}"#))
            .unwrap();
        let get_json: Value = serde_json::from_str(&get.result.content).unwrap();
        assert_eq!(get_json["success"], true);
        assert_eq!(get_json["operation"], "get");
        assert!(get_json.get("value").is_none());
    }

    #[test]
    fn config_tool_rejects_legacy_crud_shape_and_invalid_types() {
        let tool = ConfigTool::with_store(ConfigStore::new());
        for input in [
            r#"{"action":"list"}"#,
            r#"{"action":"set","key":"theme","value":"dark"}"#,
            r#"{"setting":["theme"]}"#,
            r#"[]"#,
            r#"not-json"#,
        ] {
            assert!(matches!(
                tool.execute(&make_tool_use(input)),
                Err(ToolError::InvalidInput { .. })
            ));
        }
    }
}
