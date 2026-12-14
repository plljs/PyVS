//! 钩子配置管理。
//!
//! 本模块提供钩子配置的加载和保存功能。

use crate::types::{HookConfig, HookEventType, HookExecType};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;

/// 钩子配置文件。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HooksConfigFile {
    /// 钩子列表。
    pub hooks: Vec<HookConfig>,
    /// HTTP 钩子允许访问的主机列表（域名或 IP 字面量）。默认为空，即拒绝环回、内网等地址。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub http_allowlist: Vec<String>,
}

/// 钩子配置管理器。
#[derive(Debug)]
pub struct HooksConfigManager {
    /// 配置文件路径。
    config_path: PathBuf,
    /// 配置。
    config: HooksConfigFile,
}

impl HooksConfigManager {
    /// 创建钩子配置管理器。
    pub fn new(config_path: PathBuf) -> Self {
        Self {
            config_path,
            config: HooksConfigFile::default(),
        }
    }

    /// 从文件加载配置。
    pub fn load(&mut self) -> Result<(), String> {
        if self.config_path.exists() {
            let content = std::fs::read_to_string(&self.config_path).map_err(|e| e.to_string())?;
            self.config = load_hooks_config_from_str(&content)?;
        }
        Ok(())
    }

    /// 保存配置到文件。
    pub fn save(&self) -> Result<(), String> {
        let content = serde_json::to_string_pretty(&self.config).map_err(|e| e.to_string())?;
        std::fs::write(&self.config_path, content).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 获取所有钩子。
    pub fn hooks(&self) -> &[HookConfig] {
        &self.config.hooks
    }

    /// 添加钩子。
    pub fn add_hook(&mut self, hook: HookConfig) {
        self.config.hooks.push(hook);
    }

    /// 删除钩子。
    pub fn remove_hook(&mut self, name: &str) {
        self.config.hooks.retain(|h| h.name != name);
    }

    /// 获取钩子。
    pub fn get_hook(&self, name: &str) -> Option<&HookConfig> {
        self.config.hooks.iter().find(|h| h.name == name)
    }
}

/// 创建默认钩子配置。
pub fn default_hooks_config() -> HooksConfigFile {
    HooksConfigFile {
        hooks: vec![HookConfig {
            name: "safety_check".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo 'Safety check passed'".to_string(),
            timeout_secs: 10,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        }],
        http_allowlist: Vec::new(),
    }
}

/// 从 JSON 文本加载 hooks 配置。
///
/// 支持 Rust 原生 `{"hooks":[...]}`，也支持 TS `.poem/settings.json`
/// 中的旧版 `hooks` record 结构。
pub fn load_hooks_config_from_str(source: &str) -> Result<HooksConfigFile, String> {
    let value = serde_json::from_str::<Value>(source).map_err(|error| error.to_string())?;
    load_hooks_config_from_value(&value)
}

/// 从 JSON 值加载 hooks 配置。
///
/// `value` 可以是完整配置对象，也可以是旧版 settings 的顶层 `hooks` 字段。
pub fn load_hooks_config_from_value(value: &Value) -> Result<HooksConfigFile, String> {
    if value.get("hooks").and_then(Value::as_array).is_some() {
        return serde_json::from_value::<HooksConfigFile>(value.clone())
            .map_err(|error| error.to_string());
    }
    let hooks_value = match value.get("hooks") {
        Some(hooks) => hooks,
        None => value,
    };
    let object = hooks_value
        .as_object()
        .ok_or_else(|| "Expected hooks config object".to_string())?;
    parse_legacy_hooks_object(object)
}

fn parse_legacy_hooks_object(object: &Map<String, Value>) -> Result<HooksConfigFile, String> {
    let mut hooks = Vec::new();
    for (event_name, matchers_value) in object {
        let event_type = parse_hook_event_type(event_name)
            .ok_or_else(|| format!("Invalid hook event at hooks.{event_name}"))?;
        let matchers = matchers_value
            .as_array()
            .ok_or_else(|| format!("Expected array at hooks.{event_name}"))?;
        for (matcher_index, matcher_value) in matchers.iter().enumerate() {
            let matcher_object = matcher_value
                .as_object()
                .ok_or_else(|| format!("Expected object at hooks.{event_name}.{matcher_index}"))?;
            let tool_pattern = matcher_object
                .get("matcher")
                .and_then(Value::as_str)
                .filter(|matcher| !matcher.is_empty())
                .map(ToString::to_string);
            let commands = matcher_object
                .get("hooks")
                .ok_or_else(|| {
                    format!("Missing required field at hooks.{event_name}.{matcher_index}.hooks")
                })?
                .as_array()
                .ok_or_else(|| {
                    format!("Expected array at hooks.{event_name}.{matcher_index}.hooks")
                })?;
            for (hook_index, command_value) in commands.iter().enumerate() {
                hooks.push(parse_legacy_hook_command(
                    &event_type,
                    event_name,
                    matcher_index,
                    tool_pattern.clone(),
                    hook_index,
                    command_value,
                )?);
            }
        }
    }
    Ok(HooksConfigFile {
        hooks,
        http_allowlist: Vec::new(),
    })
}

fn parse_legacy_hook_command(
    event_type: &HookEventType,
    event_name: &str,
    matcher_index: usize,
    tool_pattern: Option<String>,
    hook_index: usize,
    value: &Value,
) -> Result<HookConfig, String> {
    let path = format!("hooks.{event_name}.{matcher_index}.hooks.{hook_index}");
    let object = value
        .as_object()
        .ok_or_else(|| format!("Expected object at {path}"))?;
    let hook_type = object
        .get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Expected string at {path}.type"))?;
    let (exec_type, target_key) = match hook_type {
        "command" => (HookExecType::Command, "command"),
        "prompt" => (HookExecType::Prompt, "prompt"),
        "agent" => (HookExecType::Agent, "prompt"),
        "http" => (HookExecType::Http, "url"),
        _ => {
            return Err(format!(
                "Invalid value at {path}.type. Expected one of: command | prompt | http | agent"
            ));
        }
    };
    let exec_target = object
        .get(target_key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("Expected string at {path}.{target_key}"))?
        .to_string();
    let timeout_secs = match object.get("timeout") {
        Some(Value::Number(number)) => number
            .as_u64()
            .filter(|timeout| *timeout > 0)
            .ok_or_else(|| format!("Expected positive number at {path}.timeout"))?,
        Some(_) => return Err(format!("Expected positive number at {path}.timeout")),
        None => 30,
    };
    let enabled = object
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let skill_root = object
        .get("skillRoot")
        .or_else(|| object.get("skill_root"))
        .and_then(Value::as_str)
        .map(ToString::to_string);
    Ok(HookConfig {
        name: legacy_hook_name(
            event_name,
            tool_pattern.as_deref(),
            matcher_index,
            hook_index,
        ),
        event_type: event_type.clone(),
        exec_type,
        exec_target,
        timeout_secs,
        enabled,
        tool_pattern,
        skill_root,
    })
}

fn legacy_hook_name(
    event_name: &str,
    matcher: Option<&str>,
    matcher_index: usize,
    hook_index: usize,
) -> String {
    let matcher_name = matcher
        .filter(|value| !value.is_empty())
        .unwrap_or("all")
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '_' || character == '-' {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    format!("legacy:{event_name}:{matcher_name}:{matcher_index}:{hook_index}")
}

fn parse_hook_event_type(name: &str) -> Option<HookEventType> {
    Some(match name {
        "PreToolUse" => HookEventType::PreToolUse,
        "PostToolUse" => HookEventType::PostToolUse,
        "PostToolUseFailure" => HookEventType::PostToolUseFailure,
        "PermissionDenied" => HookEventType::PermissionDenied,
        "Notification" => HookEventType::Notification,
        "UserPromptSubmit" => HookEventType::UserPromptSubmit,
        "SessionStart" => HookEventType::SessionStart,
        "Stop" => HookEventType::Stop,
        "StopFailure" => HookEventType::StopFailure,
        "SubagentStart" => HookEventType::SubagentStart,
        "SubagentStop" => HookEventType::SubagentStop,
        "PreCompact" => HookEventType::PreCompact,
        "PostCompact" => HookEventType::PostCompact,
        "SessionEnd" => HookEventType::SessionEnd,
        "PermissionRequest" => HookEventType::PermissionRequest,
        "Setup" => HookEventType::Setup,
        "PreSession" => HookEventType::PreSession,
        "PostSession" => HookEventType::PostSession,
        "PreMessage" => HookEventType::PreMessage,
        "PostMessage" => HookEventType::PostMessage,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hooks_config_manager() {
        let temp_dir = std::env::temp_dir().join("poem_hooks_test");
        let _ = std::fs::create_dir_all(&temp_dir);
        let config_path = temp_dir.join("hooks.json");

        let mut manager = HooksConfigManager::new(config_path.clone());
        manager.add_hook(HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo test".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        });

        let _ = manager.save();
        let mut manager2 = HooksConfigManager::new(config_path);
        let _ = manager2.load();
        assert_eq!(manager2.hooks().len(), 1);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn native_hooks_config_still_loads() {
        let config = load_hooks_config_from_str(
            r#"{
              "hooks": [{
                "name": "prompt_guard",
                "event_type": "PreToolUse",
                "exec_type": "Prompt",
                "exec_target": "review $ARGUMENTS",
                "timeout_secs": 12,
                "enabled": true,
                "tool_pattern": "Echo",
                "skill_root": null
              }]
            }"#,
        )
        .unwrap();
        assert_eq!(config.hooks.len(), 1);
        assert_eq!(config.hooks[0].name, "prompt_guard");
        assert_eq!(config.hooks[0].exec_type, HookExecType::Prompt);
    }

    #[test]
    fn legacy_settings_hooks_prompt_config_loads() {
        let config = load_hooks_config_from_str(
            r#"{
              "hooks": {
                "PreToolUse": [{
                  "matcher": "Echo",
                  "hooks": [{"type": "prompt", "prompt": "review $ARGUMENTS", "timeout": 7}]
                }]
              }
            }"#,
        )
        .unwrap();
        assert_eq!(config.hooks.len(), 1);
        let hook = &config.hooks[0];
        assert_eq!(hook.event_type, HookEventType::PreToolUse);
        assert_eq!(hook.exec_type, HookExecType::Prompt);
        assert_eq!(hook.exec_target, "review $ARGUMENTS");
        assert_eq!(hook.timeout_secs, 7);
        assert_eq!(hook.tool_pattern.as_deref(), Some("Echo"));
        assert!(hook.name.starts_with("legacy:PreToolUse:Echo:0:0"));
    }

    #[test]
    fn legacy_top_level_hooks_object_loads_all_exec_types() {
        let config = load_hooks_config_from_str(
            r#"{
              "PostToolUse": [{
                "matcher": "",
                "hooks": [
                  {"type": "command", "command": "echo ok"},
                  {"type": "http", "url": "https://hooks.example.test"},
                  {"type": "agent", "prompt": "verify"}
                ]
              }]
            }"#,
        )
        .unwrap();
        assert_eq!(config.hooks.len(), 3);
        assert_eq!(config.hooks[0].exec_type, HookExecType::Command);
        assert_eq!(config.hooks[0].tool_pattern, None);
        assert_eq!(config.hooks[1].exec_type, HookExecType::Http);
        assert_eq!(config.hooks[2].exec_type, HookExecType::Agent);
    }

    #[test]
    fn legacy_hooks_config_rejects_unknown_event_and_type() {
        let invalid_event = load_hooks_config_from_str(r#"{"hooks":{"Unknown":[]}}"#).unwrap_err();
        assert!(invalid_event.contains("Invalid hook event"));

        let invalid_type = load_hooks_config_from_str(
            r#"{"hooks":{"PreToolUse":[{"hooks":[{"type":"other"}]}]}}"#,
        )
        .unwrap_err();
        assert!(invalid_type.contains("Expected one of"));
    }
}
