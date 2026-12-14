//! 配置命令子系统。
//!
//! 本模块实现 `config get`、`config set`、`config validate`、`config schema` 四个子命令，
//! 供 CLI 层调用。每个命令接收已解析的 `ResolvedConfig` 或配置路径，返回结构化结果。

#[cfg(test)]
use crate::loader::read_project_config_file;
use crate::schema::{
    AttributionConfig, AutoModePromptConfig, ChannelPluginAllowlistEntry, ConfigError,
    ConfigMarketplaceSource, CustomizationSurface, ExtraKnownMarketplaceEntry,
    FileSuggestionConfig, McpServerPolicyEntry, POEM_CODE_SETTINGS_SCHEMA_URL, PluginConfig,
    ProjectConfig, ResolvedConfig, SpinnerTipsOverrideConfig, SpinnerVerbsConfig, SshConfigEntry,
    StatusLineConfig, StrictPluginOnlyCustomization, XaaIdpConfig,
};
use crate::validation::validate_runtime_config;
use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const PREFERRED_NOTIF_CHANNEL_OPTIONS: &[&str] = &[
    "auto",
    "iterm2",
    "iterm2_with_bell",
    "terminal_bell",
    "kitty",
    "ghostty",
    "notifications_disabled",
];
const EDITOR_MODE_OPTIONS: &[&str] = &["normal", "vim"];
const TEAMMATE_MODE_OPTIONS: &[&str] = &["auto", "tmux", "in-process"];
const THEME_OPTIONS: &[&str] = &[
    "auto",
    "system",
    "dark",
    "light",
    "dark-daltonized",
    "light-daltonized",
    "dark-ansi",
    "light-ansi",
];
const DEFAULT_VIEW_OPTIONS: &[&str] = &["chat", "transcript"];

#[cfg(test)]
thread_local! {
    static TEST_CONFIG_BACKUP_DIR: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn set_test_config_backup_dir(path: Option<PathBuf>) {
    TEST_CONFIG_BACKUP_DIR.with(|dir| {
        *dir.borrow_mut() = path;
    });
}

/// 旧 settings 中保存的伙伴配置。
///
/// 字段名保持 TS 版 `StoredCompanion` 的 JSON 形状：`hatchedAt` 使用 camelCase。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCompanionConfig {
    /// 伙伴名称。
    pub name: String,
    /// 伙伴性格描述。
    pub personality: String,
    /// 孵化时间戳。
    pub hatched_at: u64,
}

impl LegacyCompanionConfig {
    /// 构造旧 settings 伙伴配置。
    pub fn new(name: impl Into<String>, personality: impl Into<String>, hatched_at: u64) -> Self {
        Self {
            name: name.into(),
            personality: personality.into(),
            hatched_at,
        }
    }
}

/// 配置命令执行结果。
#[derive(Debug, Clone, PartialEq)]
pub enum CommandOutput {
    /// 获取到的配置值。
    Value {
        /// 配置键。
        key: String,
        /// 配置值（已脱敏）。
        value: String,
    },
    /// 设置成功。
    SetOk {
        /// 配置键。
        key: String,
        /// 新值。
        value: String,
    },
    /// 校验通过。
    ValidateOk {
        /// 校验消息。
        message: String,
    },
    /// 校验失败。
    ValidateFail {
        /// 错误列表。
        errors: Vec<String>,
    },
    /// JSON schema 输出。
    Schema {
        /// JSON 格式的 schema 文本。
        json: String,
    },
}

#[path = "config_keys.rs"]
mod config_keys;

fn unknown_config_key(key: &str) -> ConfigError {
    ConfigError::InvalidField {
        field: key.to_string(),
        reason: t("config.unknownConfigKey"),
    }
}

fn config_key(key: &str) -> Result<&'static config_keys::ConfigKey, ConfigError> {
    config_keys::CONFIG_KEYS
        .iter()
        .find(|spec| spec.name == key)
        .ok_or_else(|| unknown_config_key(key))
}

pub(crate) fn configuration_key_roots() -> std::collections::BTreeSet<&'static str> {
    config_keys::CONFIG_KEYS
        .iter()
        .filter_map(|key| key.name.split('.').next())
        .collect()
}

/// 执行 `config get` 命令。
///
/// `config` 是已解析的运行配置；`key` 是配置键名（如 `api.model`、`api.base_url`）。
/// 返回值是键对应的值；敏感字段（api_key）会被脱敏。
/// 该函数不写入磁盘。
pub fn config_get(config: &ResolvedConfig, key: &str) -> Result<CommandOutput, ConfigError> {
    let normalized_key = normalize_config_key(key);
    let value = (config_key(normalized_key)?.get)(config)?;
    Ok(CommandOutput::Value {
        key: normalized_key.to_string(),
        value,
    })
}

/// 执行 `config set` 命令。
///
/// `config_path` 是配置文件路径；`key` 是配置键名；`value` 是新值。
/// 返回值确认设置成功。该函数会写入配置文件。
/// 敏感字段（api_key）在写入前不会被脱敏。
pub fn config_set(
    config_path: &Path,
    key: &str,
    value: &str,
) -> Result<CommandOutput, ConfigError> {
    let normalized_key = normalize_config_key(key);
    // 读取现有配置（如果存在）
    let mut config = if config_path.is_file() {
        crate::loader::read_legacy_settings_config_file(config_path)?
    } else {
        ProjectConfig::default()
    };

    (config_key(normalized_key)?
        .set
        .ok_or_else(|| unknown_config_key(key))?)(&mut config, key, value)?;

    // 设置来源是有效的部分覆盖层。解析器会有意保留
    // 缺失的必需运行时字段为空，因此应验证填充后的副本，而不是
    // 拒绝对最小设置文件的每次定向编辑。
    let mut validation_config = config.clone();
    let defaults = ProjectConfig::default();
    if validation_config.language.trim().is_empty() {
        validation_config.language = defaults.language;
    }
    if validation_config.api.format.trim().is_empty() {
        validation_config.api.format = defaults.api.format;
    }
    if validation_config.diff_tool.trim().is_empty() {
        validation_config.diff_tool = defaults.diff_tool;
    }
    if validation_config.permission_mode.trim().is_empty() {
        validation_config.permission_mode = defaults.permission_mode;
    }
    validate_runtime_config(&validation_config)?;
    update_json_config_with_plugin_intent(
        config_path,
        normalized_key == "enabledPlugins",
        |root| apply_config_set_json_update(root, normalized_key, &config),
    )?;

    Ok(CommandOutput::SetOk {
        key: normalized_key.to_string(),
        value: if normalized_key.contains("api_key") {
            "<redacted>".to_string()
        } else {
            value.to_string()
        },
    })
}

/// 执行 `config reset`：从配置文件删除可写键（对齐 TS settings 删除语义）。
///
/// 只支持 [`config_set`] 已支持的键；未知键返回错误。
pub fn config_reset(config_path: &Path, key: &str) -> Result<CommandOutput, ConfigError> {
    let normalized_key = normalize_config_key(key);
    if !config_reset_supported_key(normalized_key) {
        return Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.unknownKeyOrResetNotSupported"),
        });
    }

    update_json_config_with_plugin_intent(
        config_path,
        normalized_key == "enabledPlugins",
        |root| {
            apply_config_reset_json_update(root, normalized_key)?;
            Ok(())
        },
    )?;

    Ok(CommandOutput::SetOk {
        key: normalized_key.to_string(),
        value: "<removed>".to_string(),
    })
}

fn config_reset_supported_key(normalized_key: &str) -> bool {
    config_key(normalized_key).is_ok_and(|spec| spec.reset.is_some())
}

fn apply_config_reset_json_update(
    root: &mut serde_json::Map<String, serde_json::Value>,
    normalized_key: &str,
) -> Result<(), ConfigError> {
    (config_key(normalized_key)?
        .reset
        .ok_or_else(|| unknown_config_key(normalized_key))?)(root, normalized_key)?;
    Ok(())
}

fn normalize_config_key(key: &str) -> &str {
    match key {
        "api.baseUrl" => "api.base_url",
        "api.apiKey" => "api.api_key",
        "api.maxTokens" => "api.max_tokens",
        "api.topP" => "api.top_p",
        "api.timeout" => "api.timeout_ms",
        "api.retry" => "api.retry_count",
        "api.proxy" => "api.proxy_url",
        "model" => "api.model",
        "permissionMode" => "permission_mode",
        "uiMode" => "ui_mode",
        _ => key,
    }
}

fn apply_config_set_json_update(
    root: &mut serde_json::Map<String, serde_json::Value>,
    normalized_key: &str,
    config: &ProjectConfig,
) -> Result<(), ConfigError> {
    ensure_config_set_base_fields(root, config)?;
    (config_key(normalized_key)?
        .write
        .ok_or_else(|| unknown_config_key(normalized_key))?)(root, config, normalized_key)?;
    if let Some(field) = normalized_key.strip_prefix("api.") {
        let api = serde_json::to_value(&config.api).map_err(|error| ConfigError::InvalidField {
            field: normalized_key.into(),
            reason: error.to_string(),
        })?;
        sync_api_field_aliases(
            root,
            field,
            api.get(field).cloned().unwrap_or(serde_json::Value::Null),
        );
    }
    Ok(())
}

fn ensure_config_set_base_fields(
    root: &mut serde_json::Map<String, serde_json::Value>,
    config: &ProjectConfig,
) -> Result<(), ConfigError> {
    root.entry("language".to_string())
        .or_insert_with(|| serde_json::Value::String(config.language.clone()));
    api_object_mut(root)?
        .entry("format".to_string())
        .or_insert_with(|| serde_json::Value::String(config.api.format.clone()));
    Ok(())
}

/// Keep legacy GUI/CLI spellings synchronized when an API setting changes.
pub fn sync_api_field_aliases(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: serde_json::Value,
) {
    let aliases: &[&str] = match key {
        "base_url" => &["baseUrl"],
        "api_key" => &["apiKey"],
        "max_tokens" => &["maxTokens"],
        "top_p" => &["topP"],
        "timeout_ms" => &["timeout", "timeoutMs"],
        "retry_count" => &["retry", "retries", "retryCount"],
        "retry_interval_ms" => &["retryIntervalMs"],
        "proxy_url" => &["proxy", "proxyUrl"],
        _ => &[],
    };
    if let Some(api) = root
        .get_mut("api")
        .and_then(serde_json::Value::as_object_mut)
    {
        if value.is_null() {
            api.remove(key);
        } else {
            api.insert(key.into(), value.clone());
        }
        for alias in aliases {
            if api.contains_key(*alias) {
                if value.is_null() {
                    api.remove(*alias);
                } else {
                    api.insert((*alias).into(), value.clone());
                }
            }
        }
    }
    for alias in std::iter::once(key).chain(aliases.iter().copied()) {
        if root.contains_key(alias) {
            if value.is_null() {
                root.remove(alias);
            } else {
                root.insert(alias.into(), value.clone());
            }
        }
    }
}

fn api_object_mut(
    root: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<&mut serde_json::Map<String, serde_json::Value>, ConfigError> {
    let api = root
        .entry("api".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    api.as_object_mut()
        .ok_or_else(|| ConfigError::InvalidField {
            field: "api".to_string(),
            reason: t("config.apiMustBeObject"),
        })
}

fn set_optional_api_string(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &Option<String>,
) -> Result<(), ConfigError> {
    let api = api_object_mut(root)?;
    set_optional_string(api, key, value);
    Ok(())
}

fn set_optional_root_string(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &Option<String>,
) {
    set_optional_string(root, key, value);
}

fn set_optional_remote_string(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &Option<String>,
) -> Result<(), ConfigError> {
    let remote = root
        .entry("remote".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let Some(remote) = remote.as_object_mut() else {
        return Err(ConfigError::InvalidField {
            field: "remote".to_string(),
            reason: t("config.remoteMustBeObject"),
        });
    };
    set_optional_string(remote, key, value);
    Ok(())
}

fn set_worktree_string_array(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    values: &[String],
) -> Result<(), ConfigError> {
    let worktree = root
        .entry("worktree".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    let Some(worktree) = worktree.as_object_mut() else {
        return Err(ConfigError::InvalidField {
            field: "worktree".to_string(),
            reason: t("config.worktreeMustBeObject"),
        });
    };
    worktree.insert(
        key.to_string(),
        serde_json::Value::Array(
            values
                .iter()
                .map(|value| serde_json::Value::String(value.clone()))
                .collect(),
        ),
    );
    Ok(())
}

fn set_optional_string(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &Option<String>,
) {
    if let Some(value) = value {
        object.insert(
            key.to_string(),
            serde_json::Value::String(value.to_string()),
        );
    } else {
        object.remove(key);
    }
}

fn set_optional_root_bool(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<bool>,
) {
    if let Some(value) = value {
        root.insert(key.to_string(), serde_json::Value::Bool(value));
    } else {
        root.remove(key);
    }
}

fn set_optional_root_json_value(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<serde_json::Value>,
) -> Result<(), ConfigError> {
    if let Some(value) = value {
        if value.is_null() {
            return Err(ConfigError::InvalidField {
                field: key.to_string(),
                reason: t("config.jsonSerializeFailed"),
            });
        }
        root.insert(key.to_string(), value);
    } else {
        root.remove(key);
    }
    Ok(())
}

fn set_root_string_array(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &[String],
) {
    root.insert(
        key.to_string(),
        serde_json::Value::Array(
            value
                .iter()
                .map(|item| serde_json::Value::String(item.clone()))
                .collect(),
        ),
    );
}

fn set_root_string_map(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &BTreeMap<String, String>,
) {
    root.insert(
        key.to_string(),
        serde_json::Value::Object(
            value
                .iter()
                .map(|(entry_key, entry_value)| {
                    (
                        entry_key.clone(),
                        serde_json::Value::String(entry_value.clone()),
                    )
                })
                .collect(),
        ),
    );
}

fn set_root_json_value(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: serde_json::Value,
) {
    root.insert(key.to_string(), value);
}

fn set_optional_root_u64(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<u64>,
) {
    if let Some(value) = value {
        root.insert(
            key.to_string(),
            serde_json::Value::Number(serde_json::Number::from(value)),
        );
    } else {
        root.remove(key);
    }
}

fn set_optional_root_i64(
    root: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: Option<i64>,
) {
    if let Some(value) = value {
        root.insert(
            key.to_string(),
            serde_json::Value::Number(serde_json::Number::from(value)),
        );
    } else {
        root.remove(key);
    }
}

/// 写回 permissions.allow / permissions.deny 规则。
///
/// `config_path` 是目标配置文件；`rule` 是旧 settings 兼容的规则文本，例如
/// `WebFetch(domain:example.com)`；`allow` 表示写入 allow 还是 deny。函数会保留
/// 文件中的未知字段，只局部更新 `permissions` 对象。
pub fn persist_permission_rule(
    config_path: &Path,
    rule: &str,
    allow: bool,
) -> Result<CommandOutput, ConfigError> {
    let target_key = if allow { "allow" } else { "deny" };
    let opposite_key = if allow { "deny" } else { "allow" };
    update_json_config(config_path, |root| {
        let permissions = permissions_object_mut(root)?;
        append_json_permission_rule_unique(permissions, target_key, rule)?;
        remove_json_permission_rule_value(permissions, opposite_key, rule);
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: format!("permissions.{target_key}"),
        value: rule.to_string(),
    })
}

/// 追加旧 settings 权限规则到指定行为数组。
///
/// 与 TS `persistPermissionUpdate(addRules)` 对齐：支持 allow / deny / ask，
/// 只局部更新 `permissions` 对象并保留未知字段。allow/deny 之间仍保持旧
/// `persist_permission_rule` 的互斥清理语义；ask 不清理其它行为。
pub fn persist_permission_rule_for_behavior(
    config_path: &Path,
    rule: &str,
    behavior: &str,
) -> Result<CommandOutput, ConfigError> {
    if !matches!(behavior, "allow" | "deny" | "ask") {
        return Err(ConfigError::InvalidField {
            field: "permissions".to_string(),
            reason: t_with_params(
                "config.unsupportedPermissionBehavior",
                &[("behavior", behavior)],
            ),
        });
    }
    update_json_config(config_path, |root| {
        let permissions = permissions_object_mut(root)?;
        append_json_permission_rule_unique(permissions, behavior, rule)?;
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: format!("permissions.{behavior}"),
        value: rule.to_string(),
    })
}

/// 删除旧 settings 指定行为数组中的权限规则。
pub fn remove_permission_rule_for_behavior(
    config_path: &Path,
    rule: &str,
    behavior: &str,
) -> Result<CommandOutput, ConfigError> {
    if !matches!(behavior, "allow" | "deny" | "ask") {
        return Err(ConfigError::InvalidField {
            field: "permissions".to_string(),
            reason: t_with_params(
                "config.unsupportedPermissionBehavior",
                &[("behavior", behavior)],
            ),
        });
    }

    update_json_config(config_path, |root| {
        let permissions = permissions_object_mut(root)?;
        remove_json_permission_rule_value(permissions, behavior, rule);
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: format!("permissions.{behavior}"),
        value: rule.to_string(),
    })
}

/// 原子地替换所有权限行为数组，同时保留未知设置。
pub fn replace_permission_rule_sets(
    config_path: &Path,
    allow: &[String],
    deny: &[String],
    ask: &[String],
) -> Result<CommandOutput, ConfigError> {
    update_json_config(config_path, |root| {
        let permissions = permissions_object_mut(root)?;
        permissions.insert(
            "allow".to_string(),
            serde_json::Value::Array(
                allow
                    .iter()
                    .cloned()
                    .map(serde_json::Value::String)
                    .collect(),
            ),
        );
        permissions.insert(
            "deny".to_string(),
            serde_json::Value::Array(
                deny.iter()
                    .cloned()
                    .map(serde_json::Value::String)
                    .collect(),
            ),
        );
        permissions.insert(
            "ask".to_string(),
            serde_json::Value::Array(ask.iter().cloned().map(serde_json::Value::String).collect()),
        );
        Ok(())
    })?;
    Ok(CommandOutput::SetOk {
        key: "permissions".to_string(),
        value: format!(
            "allow={},deny={},ask={}",
            allow.len(),
            deny.len(),
            ask.len()
        ),
    })
}

/// 替换旧 settings 指定行为数组中的全部权限规则。
pub fn replace_permission_rules_for_behavior(
    config_path: &Path,
    rules: &[String],
    behavior: &str,
) -> Result<CommandOutput, ConfigError> {
    if !matches!(behavior, "allow" | "deny" | "ask") {
        return Err(ConfigError::InvalidField {
            field: "permissions".to_string(),
            reason: t_with_params(
                "config.unsupportedPermissionBehavior",
                &[("behavior", behavior)],
            ),
        });
    }

    update_json_config(config_path, |root| {
        let permissions = permissions_object_mut(root)?;
        permissions.insert(
            behavior.to_string(),
            serde_json::Value::Array(
                rules
                    .iter()
                    .map(|rule| serde_json::Value::String(rule.clone()))
                    .collect(),
            ),
        );
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: format!("permissions.{behavior}"),
        value: rules.join(","),
    })
}

/// 写回旧 settings `permissions.additionalDirectories`。
pub fn persist_additional_directories(
    config_path: &Path,
    directories: &[String],
    add: bool,
) -> Result<CommandOutput, ConfigError> {
    update_json_config(config_path, |root| {
        let permissions = permissions_object_mut(root)?;
        if add {
            for directory in directories {
                append_json_string_array_unique(permissions, "additionalDirectories", directory)?;
            }
        } else {
            for directory in directories {
                remove_json_string_array_value_exact(
                    permissions,
                    "additionalDirectories",
                    directory,
                );
            }
        }
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "permissions.additionalDirectories".to_string(),
        value: directories.join(","),
    })
}

/// 写回旧 settings `permissions.defaultMode`。
pub fn persist_permission_default_mode(
    config_path: &Path,
    mode: &str,
) -> Result<CommandOutput, ConfigError> {
    update_json_config(config_path, |root| {
        let permissions = permissions_object_mut(root)?;
        permissions.insert(
            "defaultMode".to_string(),
            serde_json::Value::String(mode.to_string()),
        );
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "permissions.defaultMode".to_string(),
        value: mode.to_string(),
    })
}

/// 写回旧全局布尔配置字段。
///
/// `config_path` 是当前加载的配置文件路径；`key` 只能是旧 REPL 已存在的根字段。
/// 函数会保留文件中的未知字段，只局部更新目标布尔值。
pub fn persist_legacy_bool_field(
    config_path: &Path,
    key: &str,
    bool_value: bool,
) -> Result<CommandOutput, ConfigError> {
    if !matches!(
        key,
        "hasAcknowledgedCostThreshold"
            | "idleReturnDismissed"
            | "autoConnectIde"
            | "autoInstallIdeExtension"
            | "hasIdeAutoConnectDialogBeenShown"
            | "skipWebFetchPreflight"
            | "fastMode"
            | "voiceEnabled"
            | "hasVisitedExtraUsage"
            | "poemInChromeDefaultEnabled"
            | "shiftEnterKeyBindingInstalled"
            | "optionAsMetaKeyInstalled"
    ) {
        return Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.notAllowedLegacyBooleanField"),
        });
    }
    update_json_config(config_path, |root| {
        root.insert(key.to_string(), serde_json::Value::Bool(bool_value));
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: key.to_string(),
        value: bool_value.to_string(),
    })
}

/// 读取旧 settings 中的 `companion` 配置。
///
/// 旧版可能遗留 `bones` 等派生字段；本函数只返回 soul 与 hatch 时间，调用方负责
/// 通过 user id 重新派生 bones。
pub fn read_legacy_companion_field(
    config_path: &Path,
) -> Result<Option<LegacyCompanionConfig>, ConfigError> {
    let value = read_json_config(config_path)?;
    let Some(companion) = value.get("companion") else {
        return Ok(None);
    };
    if companion.is_null() {
        return Ok(None);
    }
    let Some(object) = companion.as_object() else {
        return Err(ConfigError::InvalidField {
            field: "companion".to_string(),
            reason: t("config.companionMustBeObject"),
        });
    };
    let name = object
        .get("name")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ConfigError::InvalidField {
            field: "companion.name".to_string(),
            reason: t("config.cannotBeEmpty"),
        })?;
    let personality = object
        .get("personality")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ConfigError::InvalidField {
            field: "companion.personality".to_string(),
            reason: t("config.cannotBeEmpty"),
        })?;
    let hatched_at = object
        .get("hatchedAt")
        .and_then(|value| value.as_u64())
        .or_else(|| object.get("hatched_at").and_then(|value| value.as_u64()))
        .ok_or_else(|| ConfigError::InvalidField {
            field: "companion.hatchedAt".to_string(),
            reason: t("config.mustBeNonNegativeInteger"),
        })?;
    Ok(Some(LegacyCompanionConfig::new(
        name,
        personality,
        hatched_at,
    )))
}

/// 写回旧 settings `companion` 对象。
///
/// 函数会保留未知字段，但会规范化 companion 对象，只写入 TS 版稳定持久化字段：
/// `name`、`personality`、`hatchedAt`。
pub fn persist_legacy_companion_field(
    config_path: &Path,
    companion: &LegacyCompanionConfig,
) -> Result<CommandOutput, ConfigError> {
    update_json_config(config_path, |root| {
        root.insert(
            "companion".to_string(),
            serde_json::json!({
                "name": companion.name,
                "personality": companion.personality,
                "hatchedAt": companion.hatched_at,
            }),
        );
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "companion".to_string(),
        value: companion.name.clone(),
    })
}

/// 一次性写回旧 settings `companion` 对象和 `companionMuted` 字段。
///
/// `/buddy hatch` 需要同时创建 companion 并初始化静音状态。调用方应使用本函数避免
/// 两次独立写入造成部分落盘状态。
pub fn persist_legacy_companion_with_muted_fields(
    config_path: &Path,
    companion: &LegacyCompanionConfig,
    muted: bool,
) -> Result<CommandOutput, ConfigError> {
    update_json_config(config_path, |root| {
        root.insert(
            "companion".to_string(),
            serde_json::json!({
                "name": companion.name,
                "personality": companion.personality,
                "hatchedAt": companion.hatched_at,
            }),
        );
        root.insert("companionMuted".to_string(), serde_json::Value::Bool(muted));
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "companion".to_string(),
        value: companion.name.clone(),
    })
}

/// 删除旧 settings `companion` 对象。
///
/// 对齐 TS `/buddy release`：只删除 companion 本身，保留 `companionMuted` 和未知字段。
pub fn remove_legacy_companion_field(config_path: &Path) -> Result<CommandOutput, ConfigError> {
    update_json_config(config_path, |root| {
        root.remove("companion");
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "companion".to_string(),
        value: "<removed>".to_string(),
    })
}

/// 写回旧 settings `companionMuted` 字段。
pub fn persist_legacy_companion_muted_field(
    config_path: &Path,
    muted: bool,
) -> Result<CommandOutput, ConfigError> {
    update_json_config(config_path, |root| {
        root.insert("companionMuted".to_string(), serde_json::Value::Bool(muted));
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "companionMuted".to_string(),
        value: muted.to_string(),
    })
}

/// 设置 MCP server 的 disabled 状态。
///
/// 对齐 TS `mcpServers[name].disabled` 持久化：支持 enable/disable 操作，
/// 只局部更新 `mcpServers` 对象并保留未知字段。
pub fn persist_mcp_server_disabled(
    config_path: &Path,
    server_name: &str,
    disabled: bool,
) -> Result<CommandOutput, ConfigError> {
    if server_name.trim().is_empty() {
        return Err(ConfigError::InvalidField {
            field: "mcpServers".to_string(),
            reason: t("config.serverNameCannotBeEmpty"),
        });
    }

    update_json_config(config_path, |root| {
        let mcp_servers = mcp_servers_object_mut(root)?;
        let server_entry = mcp_servers
            .entry(server_name.to_string())
            .or_insert_with(|| serde_json::json!({}));
        if let serde_json::Value::Object(obj) = server_entry {
            obj.insert("disabled".to_string(), serde_json::Value::Bool(disabled));
        }
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: format!("mcpServers.{}.disabled", server_name),
        value: disabled.to_string(),
    })
}

/// 获取或创建 mcpServers 对象。
fn mcp_servers_object_mut(
    root: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<&mut serde_json::Map<String, serde_json::Value>, ConfigError> {
    match root.entry("mcpServers") {
        serde_json::map::Entry::Occupied(entry) => {
            if let serde_json::Value::Object(obj) = entry.into_mut() {
                Ok(obj)
            } else {
                Err(ConfigError::InvalidField {
                    field: "mcpServers".to_string(),
                    reason: t("config.mcpServersMustBeObject"),
                })
            }
        }
        serde_json::map::Entry::Vacant(entry) => Ok(entry
            .insert(serde_json::Value::Object(serde_json::Map::new()))
            .as_object_mut()
            .unwrap()),
    }
}

/// 读取旧 settings `companionMuted` 字段。
pub fn read_legacy_companion_muted_field(config_path: &Path) -> Result<Option<bool>, ConfigError> {
    let value = read_json_config(config_path)?;
    Ok(value
        .get("companionMuted")
        .and_then(|value| value.as_bool()))
}

/// 写回旧全局对象布尔配置字段中的某个条目。
///
/// 例如旧 Ink onboarding 使用 `hasIdeOnboardingBeenShown.{terminal}` 记录不同终端是否
/// 已展示。本函数只局部更新该对象，保留未知字段和其它终端条目。
pub fn persist_legacy_bool_object_entry(
    config_path: &Path,
    object_key: &str,
    entry_key: &str,
    bool_value: bool,
) -> Result<CommandOutput, ConfigError> {
    if !matches!(object_key, "hasIdeOnboardingBeenShown") {
        return Err(ConfigError::InvalidField {
            field: object_key.to_string(),
            reason: t("config.notAllowedLegacyBooleanObjectField"),
        });
    }
    if entry_key.trim().is_empty() {
        return Err(ConfigError::InvalidField {
            field: object_key.to_string(),
            reason: t("config.objectEntryKeyCannotBeEmpty"),
        });
    }

    update_json_config(config_path, |root| {
        let entry = root
            .entry(object_key.to_string())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        let Some(object) = entry.as_object_mut() else {
            return Err(ConfigError::InvalidField {
                field: object_key.to_string(),
                reason: t("config.mustBeObject"),
            });
        };
        object.insert(entry_key.to_string(), serde_json::Value::Bool(bool_value));
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: format!("{object_key}.{entry_key}"),
        value: bool_value.to_string(),
    })
}

/// 写回旧全局数字配置字段。
///
/// 当前用于 `ideHintShownCount`、`slackAppInstallCount` 和 `btwUseCount` 等旧全局数字字段。
/// 函数只局部更新目标字段并保留未知字段。
pub fn persist_legacy_u32_field(
    config_path: &Path,
    key: &str,
    number_value: u32,
) -> Result<CommandOutput, ConfigError> {
    if !matches!(
        key,
        "ideHintShownCount" | "slackAppInstallCount" | "btwUseCount"
    ) {
        return Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.notAllowedLegacyNumericField"),
        });
    }

    update_json_config(config_path, |root| {
        root.insert(
            key.to_string(),
            serde_json::Value::Number(serde_json::Number::from(number_value)),
        );
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: key.to_string(),
        value: number_value.to_string(),
    })
}

/// 写回旧 `/passes` 首次访问状态。
///
/// 对齐 TS `/passes`：首次访问时写入 `hasVisitedPasses=true`，并且只有在
/// `getCachedRemainingPasses()` 返回值存在时才更新 `passesLastSeenRemaining`。
/// 函数只局部更新这两个字段并保留未知字段。
pub fn persist_legacy_passes_visit(
    config_path: &Path,
    cached_remaining: Option<u32>,
) -> Result<CommandOutput, ConfigError> {
    update_json_config(config_path, |root| {
        root.insert(
            "hasVisitedPasses".to_string(),
            serde_json::Value::Bool(true),
        );
        if let Some(remaining) = cached_remaining {
            root.insert(
                "passesLastSeenRemaining".to_string(),
                serde_json::Value::Number(serde_json::Number::from(remaining)),
            );
        }
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "hasVisitedPasses".to_string(),
        value: "true".to_string(),
    })
}

/// 写回旧全局字符串配置字段。
///
/// 当前只允许 `/vim` 迁移所需的 `editorMode`，并限制为 TS 可产生的
/// `normal`/`vim`，避免把该 helper 变成任意字符串 settings 写入口。
pub fn persist_legacy_string_field(
    config_path: &Path,
    key: &str,
    string_value: &str,
) -> Result<CommandOutput, ConfigError> {
    if key != "editorMode" {
        return Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.notAllowedLegacyStringField"),
        });
    }
    if !matches!(string_value, "normal" | "vim") {
        return Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.editorModeInvalid"),
        });
    }

    update_json_config(config_path, |root| {
        root.insert(
            key.to_string(),
            serde_json::Value::String(string_value.to_string()),
        );
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: key.to_string(),
        value: string_value.to_string(),
    })
}

/// 写回旧全局 `theme` 字段。
///
/// 对齐 TS `ThemeProvider.defaultSaveTheme()`：主题选择保存到 global settings
/// 根字段 `theme`，而不是项目配置。这里只接受 `ThemePicker` 能产生的值，避免
/// 把 `theme` 混入通用旧字符串 helper。
pub fn persist_legacy_theme_field(
    config_path: &Path,
    theme: &str,
) -> Result<CommandOutput, ConfigError> {
    if !matches!(
        theme,
        "auto"
            | "system"
            | "dark"
            | "light"
            | "dark-daltonized"
            | "light-daltonized"
            | "dark-ansi"
            | "light-ansi"
    ) {
        return Err(ConfigError::InvalidField {
            field: "theme".to_string(),
            reason: t("config.themeInvalid"),
        });
    }

    update_json_config(config_path, |root| {
        root.insert(
            "theme".to_string(),
            serde_json::Value::String(theme.to_string()),
        );
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "theme".to_string(),
        value: theme.to_string(),
    })
}

/// 写回旧 localSettings `remote.defaultEnvironmentId`。
///
/// 对齐 TS `RemoteEnvironmentDialog`：选择远程环境时调用
/// `updateSettingsForSource("localSettings", { remote: { defaultEnvironmentId } })`。
/// 函数只更新这一处嵌套字段并保留其它未知字段。
pub fn persist_legacy_remote_default_environment_id(
    config_path: &Path,
    environment_id: &str,
) -> Result<CommandOutput, ConfigError> {
    if environment_id.trim().is_empty() {
        return Err(ConfigError::InvalidField {
            field: "remote.defaultEnvironmentId".to_string(),
            reason: t("config.defaultEnvironmentIdCannotBeEmpty"),
        });
    }

    update_json_config(config_path, |root| {
        let remote = root
            .entry("remote".to_string())
            .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
        let Some(remote) = remote.as_object_mut() else {
            return Err(ConfigError::InvalidField {
                field: "remote".to_string(),
                reason: t("config.remoteMustBeObject"),
            });
        };
        remote.insert(
            "defaultEnvironmentId".to_string(),
            serde_json::Value::String(environment_id.to_string()),
        );
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "remote.defaultEnvironmentId".to_string(),
        value: environment_id.to_string(),
    })
}

/// 写回或删除旧全局 `effortLevel` 字段。
///
/// 对齐 TS `/effort`：`low`/`medium`/`high` 可持久化，`max` 仅在调用方确认
/// ant 用户语义后传入；`None` 表示 `/effort auto|unset`，从 settings 中删除该字段。
/// 函数只局部更新 `effortLevel` 并保留未知字段。
pub fn persist_legacy_effort_level(
    config_path: &Path,
    effort_level: Option<&str>,
) -> Result<CommandOutput, ConfigError> {
    if let Some(value) = effort_level
        && !matches!(value, "low" | "medium" | "high" | "max")
    {
        return Err(ConfigError::InvalidField {
            field: "effortLevel".to_string(),
            reason: t("config.effortLevelInvalid"),
        });
    }

    update_json_config(config_path, |root| {
        if let Some(value) = effort_level {
            root.insert(
                "effortLevel".to_string(),
                serde_json::Value::String(value.to_string()),
            );
        } else {
            root.remove("effortLevel");
        }
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "effortLevel".to_string(),
        value: effort_level.unwrap_or("auto").to_string(),
    })
}

/// 写回或删除旧全局 `advisorModel` 字段。
///
/// 对齐 TS `/advisor`：设置时写入已校验并规范化的模型 ID，`off`/`unset` 时删除
/// `advisorModel`。函数只局部更新目标字段并保留未知字段。
pub fn persist_legacy_advisor_model(
    config_path: &Path,
    advisor_model: Option<&str>,
) -> Result<CommandOutput, ConfigError> {
    if let Some(value) = advisor_model
        && value.trim().is_empty()
    {
        return Err(ConfigError::InvalidField {
            field: "advisorModel".to_string(),
            reason: t("config.advisorModelCannotBeEmpty"),
        });
    }

    update_json_config(config_path, |root| {
        if let Some(value) = advisor_model {
            root.insert(
                "advisorModel".to_string(),
                serde_json::Value::String(value.to_string()),
            );
        } else {
            root.remove("advisorModel");
        }
        Ok(())
    })?;

    Ok(CommandOutput::SetOk {
        key: "advisorModel".to_string(),
        value: advisor_model.unwrap_or("unset").to_string(),
    })
}

/// 执行 `config validate` 命令。
///
/// `config` 是已解析的运行配置；返回值表示校验结果。
/// 该函数不写入磁盘，只做结构和语义检查。
pub fn config_validate(config: &ResolvedConfig) -> CommandOutput {
    let mut errors = Vec::new();
    let extras = serde_json::to_value(&config.project.legacy_extra).unwrap_or_default();
    errors.extend(
        crate::diagnostics::unknown_setting_keys(&extras)
            .into_iter()
            .map(|warning| warning.to_string()),
    );

    if config.project.language.trim().is_empty() {
        errors.push(t_with_params("config.errors.languageEmpty", &[]));
    }
    if config.project.api.format.trim().is_empty() {
        errors.push(t_with_params("config.errors.apiFormatEmpty", &[]));
    }
    if let Some(0) = config.project.api.timeout_ms {
        errors.push(t_with_params("config.errors.apiTimeoutMustBePositive", &[]));
    }
    if let Some(temp) = config.project.api.temperature
        && !(0.0..=2.0).contains(&temp)
    {
        errors.push(t_with_params(
            "config.errors.apiTemperatureOutOfRange",
            &[("value", &temp.to_string())],
        ));
    }
    if let Some(top_p) = config.project.api.top_p
        && !(0.0..=1.0).contains(&top_p)
    {
        errors.push(t_with_params(
            "config.errors.apiTopPOutOfRange",
            &[("value", &top_p.to_string())],
        ));
    }

    if errors.is_empty() {
        CommandOutput::ValidateOk {
            message: t_with_params("config.errors.validationPassed", &[]),
        }
    } else {
        CommandOutput::ValidateFail { errors }
    }
}

/// 执行 `config schema` 命令。
///
/// 返回值是 JSON schema 文本，描述所有支持的配置键及其类型和默认值。
/// 该函数不读取磁盘，不修改配置。
pub fn config_schema() -> CommandOutput {
    let schema = localize_schema(
        r##"{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "title": "PoemAI ProjectConfig",
    "description": "PoemAI 项目配置文件 (.poemrc.json) schema",
  "type": "object",
  "required": ["language"],
  "properties": {
    "$schema": {
      "type": "string",
      "const": "https://json.schemastore.org/poem-code-settings.json",
      "description": "JSON Schema reference for Poem Code settings"
    },
    "language": {
      "type": "string",
      "description": "语言代码，规范值为 zh-CN 或 en-US，支持 zh/en 等兼容别名",
      "enum": ["zh-CN", "en-US"],
      "default": "zh-CN"
    },
    "api": {
      "type": "object",
      "description": "API 配置",
      "properties": {
        "format": {
          "type": "string",
          "description": "API 格式：anthropic、openai 或 auto",
          "default": "auto"
        },
        "provider": {
          "type": "string",
          "description": "API provider 名称"
        },
        "baseUrl": {
          "type": "string",
          "description": "API base URL"
        },
        "apiKey": {
          "type": "string",
          "description": "API key（敏感字段）"
        },
        "model": {
          "type": "string",
          "description": "模型名称",
          "default": "claude-sonnet-4-20250514"
        },
        "maxTokens": {
          "type": "integer",
          "description": "最大输出 token 数",
          "default": 8192,
          "minimum": 1
        },
        "temperature": {
          "type": "number",
          "description": "采样温度",
          "default": 1.0,
          "minimum": 0.0,
          "maximum": 2.0
        },
        "topP": {
          "type": "number",
          "description": "top-p 采样参数",
          "default": 1.0,
          "minimum": 0.0,
          "maximum": 1.0
        },
        "timeout": {
          "type": "integer",
          "description": "超时时间（毫秒）",
          "default": 300000,
          "minimum": 1
        },
        "retry": {
          "type": "integer",
          "description": "重试次数",
          "default": 2,
          "minimum": 0
        },
        "proxy": {
          "type": "string",
          "description": "代理地址"
        }
      }
    },
    "enableAllProjectMcpServers": {
      "type": "boolean",
      "description": "是否跳过逐个授权，直接加载项目 .mcp.json 中的所有 MCP server（仅在用户级、本地、命令行和托管设置中有效；风险：仓库改了命令也会运行）"
    },
    "disabledMcpjsonServers": {
      "type": "array",
      "description": ".mcp.json 中已拒绝的 MCP server 名称列表",
      "items": { "type": "string" }
    },
    "permissions": {
      "type": "object",
      "description": "Native permission rule sets; validity is not approval and source precedence still applies",
      "properties": {
        "allow": { "type": "array", "items": { "type": "string" } },
        "deny": { "type": "array", "items": { "type": "string" } },
        "ask": { "type": "array", "items": { "type": "string" } },
        "additionalDirectories": { "type": "array", "items": { "type": "string" } },
        "defaultMode": { "type": "string", "enum": ["default", "plan", "acceptEdits", "bypassPermissions", "dontAsk", "auto", "ask", "yolo"] },
        "response_timeout_secs": { "type": ["integer", "null"], "minimum": 0 },
        "responseTimeoutSecs": { "type": ["integer", "null"], "minimum": 0 },
        "permissionResponseTimeoutSecs": { "type": ["integer", "null"], "minimum": 0 },
        "disableBypassPermissionsMode": { "type": ["string", "null"], "enum": ["disable", null] },
        "disableAutoMode": { "type": ["string", "null"], "enum": ["disable", null] }
      }
    },
    "permissionMode": {
      "type": "string",
      "description": "权限模式：default、plan、acceptEdits、bypassPermissions、dontAsk、auto、ask、yolo",
      "default": "ask",
      "enum": ["default", "plan", "acceptEdits", "bypassPermissions", "dontAsk", "auto", "ask", "yolo"]
    },
    "permissions.defaultMode": {
      "type": "string",
      "description": "TS ConfigTool 兼容路径，写入 permissions.defaultMode；值集合与 permissionMode 运行时权限模式一致",
      "default": "ask",
      "enum": ["default", "plan", "acceptEdits", "bypassPermissions", "dontAsk", "auto", "ask", "yolo"]
    },
    "diffTool": {
      "type": "string",
      "description": "差异展示工具：auto 或 terminal",
      "default": "auto",
      "enum": ["auto", "terminal"]
    },
    "plansDirectory": {
      "type": "string",
      "description": "自定义 plan 文件目录；相对路径按项目根解析且必须留在项目内"
    },
    "uiMode": {
      "type": "string",
      "description": "UI 模式：tui、web",
      "default": "tui",
      "enum": ["tui", "web"]
    },
    "autoConnectIde": {
      "type": "boolean",
      "description": "是否在启动时自动连接 IDE",
      "default": false
    },
    "autoInstallIdeExtension": {
      "type": "boolean",
      "description": "是否在 IDE 内运行时自动安装 IDE 扩展",
      "default": true
    },
    "hasIdeAutoConnectDialogBeenShown": {
      "type": "boolean",
      "description": "是否已经展示过 IDE auto-connect 确认框",
      "default": false
    },
    "alwaysThinkingEnabled": {
      "type": "boolean",
      "description": "是否启用 supported models 的 extended thinking；false 表示禁用，缺失或 true 表示自动启用",
      "default": true
    },
    "outputStyle": {
      "type": "string",
      "description": "新会话使用的内置回答风格：default、normal、balanced、concise、detailed、verbose、expert、explanatory、learning、friendly、pragmatic、responsive、final-only；自定义或插件风格名称仅保存，不自动加载内容"
    },
    "proactivity": {
      "type": "string",
      "enum": ["low", "medium", "high"],
      "description": "协作主动程度：low 保留重要决策给用户，medium 自主完成已授权任务，high 主动完成范围内的后续工作；不改变权限模式、授权范围或自动允许发布"
    },
    "advisorModel": {
      "type": "string",
      "description": "server-side advisor tool 使用的 advisor model；真实 validateModel/AppState/runtime 仍由后续迁移接入"
    },
    "fastMode": {
      "type": "boolean",
      "description": "是否启用 fast mode；Rust 当前保留 settings 数据面和 /fast on/off 写回，不声称完整 FastMode runtime/model switch"
    },
    "fastModePerSessionOptIn": {
      "type": "boolean",
      "description": "fast mode 是否每个 session 重新 opt-in，不跨 session 持久化"
    },
    "agent": {
      "type": "string",
      "description": "主线程使用的 built-in/custom agent 名称"
    },
    "minimumVersion": {
      "type": "string",
      "description": "切换 stable channel 时防止降级的最低版本"
    },
    "pluginTrustMessage": {
      "type": "string",
      "description": "managed policy 中追加到 plugin trust warning 的企业文案；真实 installer/UI 展示仍由后续迁移接入"
    },
    "apiKeyHelper": {
      "type": "string",
      "description": "输出认证值/API key 的 helper 脚本路径或命令；配置层不执行该 helper"
    },
    "awsCredentialExport": {
      "type": "string",
      "description": "输出 AWS credentials export 的 helper 脚本路径或命令；配置层不执行该 helper"
    },
    "awsAuthRefresh": {
      "type": "string",
      "description": "刷新 AWS authentication 的 helper 命令；真实刷新 runtime 仍由 auth 层接入"
    },
    "gcpAuthRefresh": {
      "type": "string",
      "description": "刷新 GCP authentication 的 helper 命令；真实刷新 runtime 仍由 auth 层接入"
    },
    "xaaIdp": {
      "type": "object",
      "description": "XAA (SEP-990) IdP non-secret connection 配置；browser login、secret/keychain 与 token refresh 由 MCP/XAA runtime 处理",
      "properties": {
        "issuer": { "type": "string", "format": "uri" },
        "clientId": { "type": "string" },
        "callbackPort": { "type": "integer", "minimum": 1, "maximum": 65535 }
      },
      "required": ["issuer", "clientId"]
    },
    "sandbox": {
      "type": "object",
      "description": "SandboxSettingsSchema 数据面；保留 passthrough 字段，真实 SandboxManager/runtime/UI 由沙箱层处理",
      "additionalProperties": true,
      "properties": {
        "enabled": { "type": "boolean" },
        "failIfUnavailable": { "type": "boolean" },
        "autoAllowBashIfSandboxed": { "type": "boolean" },
        "allowUnsandboxedCommands": { "type": "boolean" },
        "protectWorkspaceMetadata": { "type": "boolean" },
        "excludedCommands": { "type": "array", "items": { "type": "string" } },
        "network": {
          "type": "object",
          "additionalProperties": true,
          "properties": {
            "allowedDomains": { "type": "array", "items": { "type": "string" } },
            "allowManagedDomainsOnly": { "type": "boolean" },
            "allowUnixSockets": { "type": "array", "items": { "type": "string" } },
            "allowAllUnixSockets": { "type": "boolean" },
            "allowLocalBinding": { "type": "boolean" },
            "httpProxyPort": { "type": "integer", "minimum": 0 },
            "socksProxyPort": { "type": "integer", "minimum": 0 }
          }
        },
        "filesystem": {
          "type": "object",
          "additionalProperties": true,
          "properties": {
            "allowWrite": { "type": "array", "items": { "type": "string" } },
            "denyWrite": { "type": "array", "items": { "type": "string" } },
            "denyRead": { "type": "array", "items": { "type": "string" } },
            "allowRead": { "type": "array", "items": { "type": "string" } },
            "allowManagedReadPathsOnly": { "type": "boolean" }
          }
        },
        "ignoreViolations": {
          "type": "object",
          "additionalProperties": { "type": "array", "items": { "type": "string" } }
        },
        "enableWeakerNestedSandbox": { "type": "boolean" },
        "enableWeakerNetworkIsolation": { "type": "boolean" },
        "ripgrep": {
          "type": "object",
          "properties": {
            "command": { "type": "string" },
            "args": { "type": "array", "items": { "type": "string" } }
          },
          "required": ["command"]
        }
      }
    },
    "hooks": {
      "type": "object",
      "description": "按 hook event 分组的 matcher/hook 配置；配置层仅保存和校验 TS HooksSchema 数据面，执行由 hooks runtime 处理",
      "additionalProperties": false,
      "properties": {
        "PreToolUse": { "$ref": "#/$defs/hookMatchers" },
        "PostToolUse": { "$ref": "#/$defs/hookMatchers" },
        "PostToolUseFailure": { "$ref": "#/$defs/hookMatchers" },
        "Notification": { "$ref": "#/$defs/hookMatchers" },
        "UserPromptSubmit": { "$ref": "#/$defs/hookMatchers" },
        "SessionStart": { "$ref": "#/$defs/hookMatchers" },
        "SessionEnd": { "$ref": "#/$defs/hookMatchers" },
        "Stop": { "$ref": "#/$defs/hookMatchers" },
        "StopFailure": { "$ref": "#/$defs/hookMatchers" },
        "SubagentStart": { "$ref": "#/$defs/hookMatchers" },
        "SubagentStop": { "$ref": "#/$defs/hookMatchers" },
        "PreCompact": { "$ref": "#/$defs/hookMatchers" },
        "PostCompact": { "$ref": "#/$defs/hookMatchers" },
        "PermissionRequest": { "$ref": "#/$defs/hookMatchers" },
        "PermissionDenied": { "$ref": "#/$defs/hookMatchers" },
        "Setup": { "$ref": "#/$defs/hookMatchers" },
        "TeammateIdle": { "$ref": "#/$defs/hookMatchers" },
        "TaskCreated": { "$ref": "#/$defs/hookMatchers" },
        "TaskCompleted": { "$ref": "#/$defs/hookMatchers" },
        "Elicitation": { "$ref": "#/$defs/hookMatchers" },
        "ElicitationResult": { "$ref": "#/$defs/hookMatchers" },
        "ConfigChange": { "$ref": "#/$defs/hookMatchers" },
        "WorktreeCreate": { "$ref": "#/$defs/hookMatchers" },
        "WorktreeRemove": { "$ref": "#/$defs/hookMatchers" },
        "InstructionsLoaded": { "$ref": "#/$defs/hookMatchers" },
        "CwdChanged": { "$ref": "#/$defs/hookMatchers" },
        "FileChanged": { "$ref": "#/$defs/hookMatchers" }
      }
    },
    "env": {
      "type": "object",
      "description": "Poem Code session 的环境变量覆盖；按 TS EnvironmentVariablesSchema 将标量值写回为字符串",
      "additionalProperties": { "type": "string" }
    },
    "mcpServers": {
      "type": "object",
      "description": "Native MCP server configurations keyed by server name; stored configuration does not establish approval, connection or tool availability",
      "additionalProperties": {
        "type": "object",
        "properties": {
          "type": { "type": ["string", "null"], "description": "Native transport selector; omitted legacy command configurations use stdio" },
          "command": { "type": ["string", "null"] },
          "args": { "type": "array", "items": { "type": "string" } },
          "url": { "type": ["string", "null"] },
          "env": { "type": "object", "additionalProperties": { "type": "string" } },
          "working_directory": { "type": ["string", "null"] },
          "cwd": { "type": ["string", "null"], "description": "Alias for working_directory" },
          "workingDirectory": { "type": ["string", "null"], "description": "Alias for working_directory" },
          "headers": { "type": "object", "additionalProperties": { "type": "string" } },
          "authToken": { "type": ["string", "null"] },
          "oauth": {
            "type": ["object", "null"],
            "properties": {
              "clientId": { "type": ["string", "null"] },
              "clientSecret": { "type": ["string", "null"] },
              "callbackPort": { "type": ["integer", "null"], "minimum": 0, "maximum": 65535 },
              "authServerMetadataUrl": { "type": ["string", "null"] },
              "redirectUri": { "type": ["string", "null"] },
              "scopes": { "type": "array", "items": { "type": "string" } }
            },
            "additionalProperties": true
          },
          "disabled": { "type": "boolean" }
        },
        "additionalProperties": true
      }
    },
    "pluginConfigs": {
      "type": "object",
      "description": "Per-plugin configuration including MCP server user configs, keyed by plugin ID (plugin@marketplace format)",
      "additionalProperties": {
        "type": "object",
        "properties": {
          "mcpServers": {
            "type": "object",
            "description": "User configuration values for MCP servers keyed by server name",
            "additionalProperties": {
              "type": "object",
              "additionalProperties": {
                "anyOf": [
                  { "type": "string" },
                  { "type": "number" },
                  { "type": "boolean" },
                  { "type": "array", "items": { "type": "string" } }
                ]
              }
            }
          },
          "options": {
            "type": "object",
            "description": "Non-sensitive option values from plugin manifest userConfig, keyed by option name. Sensitive values go to secure storage instead.",
            "additionalProperties": {
              "anyOf": [
                { "type": "string" },
                { "type": "number" },
                { "type": "boolean" },
                { "type": "array", "items": { "type": "string" } }
              ]
            }
          }
        }
      }
    },
    "enabledPlugins": {
      "type": "object",
      "description": "Enabled plugins keyed by plugin-id@marketplace-id; values match TS SettingsSchema boolean or string[] version/constraint entries",
      "additionalProperties": {
        "anyOf": [
          { "type": "boolean" },
          { "type": "array", "items": { "type": "string" } }
        ]
      }
    },
    "remote.defaultEnvironmentId": {
      "type": "string",
      "description": "远程 session 默认环境 ID；写入嵌套 remote.defaultEnvironmentId，并保留 remote 下其它字段"
    },
    "worktree.symlinkDirectories": {
      "type": "array",
      "description": "创建 worktree 后从主仓库符号链接到 worktree 的目录列表；写入嵌套 worktree.symlinkDirectories",
      "items": { "type": "string" }
    },
    "worktree.sparsePaths": {
      "type": "array",
      "description": "创建 worktree 时使用的 sparse-checkout 路径列表；写入嵌套 worktree.sparsePaths",
      "items": { "type": "string" }
    },
    "verbose": {
      "type": "boolean",
      "description": "是否显示 detailed debug output；缺失时使用 TS 默认/运行时策略"
    },
    "preferredNotifChannel": {
      "type": "string",
      "description": "首选通知通道；缺失时使用 TS 默认/运行时策略",
      "enum": ["auto", "iterm2", "iterm2_with_bell", "terminal_bell", "kitty", "ghostty", "notifications_disabled"]
    },
    "editorMode": {
      "type": "string",
      "description": "键盘绑定模式；缺失时使用 TS 默认/运行时策略",
      "enum": ["normal", "vim"]
    },
    "teammateMode": {
      "type": "string",
      "description": "队友生成模式；缺失时使用 TS 默认/运行时策略",
      "enum": ["auto", "tmux", "in-process"]
    },
    "theme": {
      "type": "string",
      "description": "UI 主题设置；auto 会由运行时按系统深浅色解析",
      "enum": ["auto", "dark", "light", "dark-daltonized", "light-daltonized", "dark-ansi", "light-ansi"]
    },
    "fileSuggestion": {
      "type": "object",
      "description": "自定义 @ mention 文件建议命令配置；配置层仅保存数据，命令执行和 UI runtime 由后续迁移接入",
      "properties": {
        "type": { "const": "command" },
        "command": { "type": "string" }
      },
      "required": ["type", "command"]
    },
    "voiceEnabled": {
      "type": "boolean",
      "description": "是否启用 voice dictation；真实启用仍需要 VOICE_MODE/OAuth/voice stream/recording/mic gate"
    },
    "remoteControlAtStartup": {
      "type": "boolean",
      "description": "是否为所有会话启用 Remote Control；缺失或 set default 表示使用 TS bridge feature gate 默认值"
    },
    "classifierPermissionsEnabled": {
      "type": "boolean",
      "description": "是否启用 Bash(prompt:...) permission rule 的 AI 分类；TS 仅在 USER_TYPE=ant 时暴露"
    },
    "minSleepDurationMs": {
      "type": "integer",
      "description": "Sleep tool 最小 sleep 时长（毫秒）；TS PROACTIVE/KAIROS settings 字段",
      "minimum": 0
    },
    "maxSleepDurationMs": {
      "type": "integer",
      "description": "Sleep tool 最大 sleep 时长（毫秒）；-1 表示 indefinite sleep",
      "minimum": -1
    },
    "promptSuggestionEnabled": {
      "type": "boolean",
      "description": "是否启用 prompt suggestions；缺失或 true 表示启用，false 表示禁用"
    },
    "showClearContextOnPlanAccept": {
      "type": "boolean",
      "description": "plan approval 接受时是否显示 clear context 选项；缺失时按 TS 默认 false"
    },
    "channelsEnabled": {
      "type": "boolean",
      "description": "Teams/Enterprise channel notifications opt-in；真实 channel runtime 仍需 managed policy 和 MCP channel 支持"
    },
    "prefersReducedMotion": {
      "type": "boolean",
      "description": "是否减少或禁用动画，用于无障碍偏好"
    },
    "showThinkingSummaries": {
      "type": "boolean",
      "description": "是否在 transcript view 展示 thinking summaries；缺失时按 TS 默认 false"
    },
    "assistant": {
      "type": "boolean",
      "description": "是否以 assistant mode 启动 Poem；真实 custom prompt/brief view/runtime 仍由后续迁移接入"
    },
    "assistantName": {
      "type": "string",
      "description": "assistant 模式展示名"
    },
    "allowedChannelPlugins": {
      "type": "array",
      "description": "Teams/Enterprise channel plugin allowlist；设置时替换默认 allowlist",
      "items": {
        "type": "object",
        "properties": {
          "marketplace": { "type": "string" },
          "plugin": { "type": "string" }
        },
        "required": ["marketplace", "plugin"]
      }
    },
    "defaultView": {
      "type": "string",
      "description": "默认 transcript view",
      "enum": ["chat", "transcript"]
    },
    "taskCompleteNotifEnabled": {
      "type": "boolean",
      "description": "Poem idle/task complete 时是否向移动端推送；真实推送仍需要 Remote Control/OAuth/push runtime"
    },
    "inputNeededNotifEnabled": {
      "type": "boolean",
      "description": "权限提示或问题等待输入时是否向移动端推送；真实推送仍需要 Remote Control/OAuth/push runtime"
    },
    "agentPushNotifEnabled": {
      "type": "boolean",
      "description": "是否允许 agent 判断需要时主动向移动端推送；真实推送仍需要 Remote Control/OAuth/push runtime"
    },
    "autoCompactEnabled": {
      "type": "boolean",
      "description": "是否在 context 即将满时自动 compact；缺失时使用 TS 默认/运行时策略"
    },
    "fileCheckpointingEnabled": {
      "type": "boolean",
      "description": "是否启用 code rewind 的 file checkpointing；缺失时使用 TS 默认/运行时策略"
    },
    "terminalProgressBarEnabled": {
      "type": "boolean",
      "description": "是否在支持的终端显示 OSC 9;4 progress indicator；缺失时使用 TS 默认/运行时策略"
    },
    "todoFeatureEnabled": {
      "type": "boolean",
      "description": "是否启用 todo/task tracking；缺失时使用 TS 默认/运行时策略"
    },
    "showTurnDuration": {
      "type": "boolean",
      "description": "是否在响应后显示 turn duration 文案；缺失时使用 TS 默认/运行时策略"
    },
    "autoMemoryEnabled": {
      "type": "boolean",
      "description": "是否启用 auto memory；缺失时使用 TS 默认语义",
      "default": true
    },
    "autoMemoryDirectory": {
      "type": "string",
      "description": "auto memory 存储目录；支持 ~/ 前缀扩展，projectSettings 中忽略以保持安全"
    },
    "autoDreamEnabled": {
      "type": "boolean",
      "description": "是否启用后台 memory consolidation（auto-dream）；显式设置时覆盖 TS server-side/GrowthBook 默认"
    },
    "skipWebFetchPreflight": {
      "type": "boolean",
      "description": "是否跳过 WebFetch 域名预检",
      "default": false
    },
    "allowedMcpServers": {
      "type": "array",
      "description": "企业 MCP server allowlist；条目必须且只能包含 serverName、serverCommand 或 serverUrl 之一",
      "items": {
        "type": "object",
        "properties": {
          "serverName": { "type": "string", "pattern": "^[a-zA-Z0-9_-]+$" },
          "serverCommand": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
          "serverUrl": { "type": "string" }
        }
      }
    },
    "deniedMcpServers": {
      "type": "array",
      "description": "企业 MCP server denylist；denylist 优先于 allowlist，条目形状同 allowedMcpServers",
      "items": {
        "type": "object",
        "properties": {
          "serverName": { "type": "string", "pattern": "^[a-zA-Z0-9_-]+$" },
          "serverCommand": { "type": "array", "items": { "type": "string" }, "minItems": 1 },
          "serverUrl": { "type": "string" }
        }
      }
    },
    "sshConfigs": {
      "type": "array",
      "description": "SSH remote connection 配置；id/name/sshHost 必填，id 用于跨 settings source 匹配",
      "items": {
        "type": "object",
        "properties": {
          "id": { "type": "string" },
          "name": { "type": "string" },
          "sshHost": { "type": "string" },
          "sshPort": { "type": "integer" },
          "sshIdentityFile": { "type": "string" },
          "startDirectory": { "type": "string" }
        },
        "required": ["id", "name", "sshHost"]
      }
    },
    "extraKnownMarketplaces": {
      "type": "object",
      "description": "仓库额外 marketplace 预注册数据面；settings source 的 key 必须等于 source.name；真实 marketplace cache/install/runtime 仍由后续迁移接入",
      "additionalProperties": {
        "type": "object",
        "properties": {
          "source": { "$ref": "#/$defs/marketplaceSource" }
        },
        "required": ["source"]
      }
    },
    "strictKnownMarketplaces": {
      "type": "array",
      "description": "企业 marketplace source allowlist policy；仅保存/校验配置数据面，不注册 marketplace",
      "items": { "$ref": "#/$defs/marketplaceSource" }
    },
    "blockedMarketplaces": {
      "type": "array",
      "description": "企业 marketplace source blocklist policy；仅保存/校验配置数据面，不执行下载",
      "items": { "$ref": "#/$defs/marketplaceSource" }
    },
    "allowManagedPermissionRulesOnly": {
      "type": "boolean",
      "description": "是否仅使用 managed settings 中的 permission allow/deny/ask 规则；真实 source gate 由权限 runtime 按 policySettings 来源解释"
    },
    "allowManagedMcpServersOnly": {
      "type": "boolean",
      "description": "是否仅从 managed settings 读取 allowedMcpServers policy；用户仍可拒绝服务器"
    },
    "strictPluginOnlyCustomization": {
      "description": "managed settings 中锁定非 plugin customization sources；可为 boolean 或 surface 数组",
      "oneOf": [
        { "type": "boolean" },
        {
          "type": "array",
          "items": { "type": "string", "enum": ["skills", "agents", "hooks", "mcp"] }
        }
      ]
    },
    "statusLine": {
      "type": "object",
      "description": "自定义 status line 命令配置；配置层仅保存数据，命令执行和 TUI 渲染由 runtime 处理",
      "properties": {
        "type": { "const": "command" },
        "command": { "type": "string" },
        "padding": { "type": "integer" }
      },
      "required": ["type", "command"]
    },
    "disableAllHooks": {
      "type": "boolean",
      "description": "是否禁用 hooks 和 statusLine 执行"
    },
    "memoryVector": {"type":["object","null"],"description":"Qdrant endpoint, collection and dimensions"},
    "memoryEmbedding": {"type":["object","null"],"description":"OpenAI-compatible embedding model configuration"},
    "memoryMode": {"type":"string","enum":["native","memos"],"default":"native"},
    "memoryReader": {"type":["object","null"],"description":"Native MemOS reader factory configuration; runtime backend support is validated during execution"},
    "memoryScheduler": {"type":"object","description":"Automatic MemOS query scheduling settings"},
    "memoryPreferenceDedup": {"type":"boolean","default":false,"description":"Deduplicate explicit preferences against authorized textual memories"},
    "memorySourcePreferences": {"type":"boolean","default":false,"description":"Extract source-filtered preferences when ingesting native multimodal messages"},
    "runtimePreferences": {
      "type": "object",
      "additionalProperties": false,
      "properties": {
        "powershellPath": {"type":"string"}, "bashPath": {"type":"string"},
        "gitDirectory": {"type":"string"}, "pythonPath": {"type":"string"}, "nodePath": {"type":"string"}, "temporaryDirectory": {"type":"string"},
        "shellCacheDirectory": {"type":"string"}
      }
    },
    "defaultShell": {
      "type": "string",
      "description": "input-box ! 命令使用的 shell",
      "enum": ["bash", "powershell"]
    },
    "allowManagedHooksOnly": {
      "type": "boolean",
      "description": "是否只运行 managed settings 中定义的 hooks"
    },
    "allowedHttpHookUrls": {
      "type": "array",
      "description": "HTTP hook URL pattern allowlist，支持 * 通配符",
      "items": { "type": "string" }
    },
    "httpHookAllowedEnvVars": {
      "type": "array",
      "description": "HTTP hook header 插值允许使用的环境变量名列表",
      "items": { "type": "string" }
    },
    "respectGitignore": {
      "type": "boolean",
      "description": "文件选择器是否遵守 .gitignore；缺失时按 TS 默认 true"
    },
    "attribution": {
      "type": "object",
      "description": "自定义 commit/PR attribution 文案；空字符串表示隐藏对应 attribution",
      "properties": {
        "commit": { "type": "string" },
        "pr": { "type": "string" }
      }
    },
    "includeCoAuthoredBy": {
      "type": "boolean",
      "description": "Deprecated attribution 兼容开关；缺失时按 TS 默认 true"
    },
    "includeGitInstructions": {
      "type": "boolean",
      "description": "是否在系统提示中包含内置 commit/PR 工作流说明；缺失时按 TS 默认 true"
    },
    "availableModels": {
      "type": "array",
      "description": "企业 model allowlist；undefined 表示全部可用，空数组表示仅默认 model 可用",
      "items": { "type": "string" }
    },
    "modelOverrides": {
      "type": "object",
      "description": "PoemAI model ID 到 provider-specific model ID 的覆盖映射",
      "additionalProperties": { "type": "string" }
    },
    "forceLoginMethod": {
      "type": "string",
      "description": "强制 OAuth 登录方式",
      "enum": ["poemaiai", "console"]
    },
    "spinnerTipsEnabled": {
      "type": "boolean",
      "description": "是否显示 spinner tips"
    },
    "spinnerVerbs": {
      "type": "object",
      "description": "自定义 spinner loading verbs；mode=append 追加默认 verbs，mode=replace 替换默认 verbs",
      "properties": {
        "mode": { "type": "string", "enum": ["append", "replace"] },
        "verbs": { "type": "array", "items": { "type": "string" } }
      },
      "required": ["mode", "verbs"]
    },
    "spinnerTipsOverride": {
      "type": "object",
      "description": "自定义 spinner tips；excludeDefault=true 且 tips 非空时只显示自定义 tips",
      "properties": {
        "excludeDefault": { "type": "boolean" },
        "tips": { "type": "array", "items": { "type": "string" } }
      },
      "required": ["tips"]
    },
    "syntaxHighlightingDisabled": {
      "type": "boolean",
      "description": "是否禁用 diff 语法高亮"
    },
    "terminalTitleFromRename": {
      "type": "boolean",
      "description": "/rename 是否更新终端 tab title；缺失时按 TS 默认 true"
    },
    "effortLevel": {
      "type": "string",
      "description": "持久化 reasoning effort；max 的可用性仍由用户类型和模型能力 runtime 判断",
      "enum": ["low", "medium", "high", "max"]
    },
    "forceLoginOrgUUID": {
      "type": "string",
      "description": "OAuth login 使用的组织 UUID"
    },
    "otelHeadersHelper": {
      "type": "string",
      "description": "输出 OpenTelemetry headers 的 helper 脚本路径"
    },
    "feedbackSurveyRate": {
      "type": "number",
      "description": "会话质量反馈出现概率",
      "minimum": 0,
      "maximum": 1
    },
    "companyAnnouncements": {
      "type": "array",
      "description": "启动时展示的企业公告列表",
      "items": { "type": "string" }
    },
    "autoUpdatesChannel": {
      "type": "string",
      "description": "自动更新 release channel",
      "enum": ["latest", "stable"]
    },
    "disableDeepLinkRegistration": {
      "type": "string",
      "description": "禁用 poem-cli:// protocol handler 注册",
      "enum": ["disable"]
    },
    "poemaiMdExcludes": {
      "type": "array",
      "description": "排除加载的 POEMAI.md glob/绝对路径",
      "items": { "type": "string" }
    },
    "cleanupPeriodDays": {
      "type": "integer",
      "description": "transcript 保留天数；0 表示完全禁用 session transcript 持久化",
      "minimum": 0
    },
    "disableAutoMode": {
      "type": "string",
      "description": "禁用 auto mode；合法值为 disable",
      "enum": ["disable"]
    },
    "skipDangerousModePermissionPrompt": {
      "type": "boolean",
      "description": "是否跳过 dangerous/bypass permissions 提示；运行时仅信任 user/local/flag/policy settings",
      "default": false
    },
    "skipAutoPermissionPrompt": {
      "type": "boolean",
      "description": "是否跳过 auto mode opt-in 提示；运行时仅信任 user/local/flag/policy settings",
      "default": false
    },
    "useAutoModeDuringPlan": {
      "type": "boolean",
      "description": "plan 模式是否使用 auto mode 语义；默认 true，任一可信 source 显式 false 时关闭",
      "default": true
    },
    "autoMode": {
      "type": "object",
      "description": "auto mode 分类器提示配置；运行时仅从 user/local/flag/policy settings 聚合",
      "properties": {
        "allow": {
          "type": "array",
          "items": { "type": "string" }
        },
        "soft_deny": {
          "type": "array",
          "items": { "type": "string" }
        },
        "deny": {
          "type": "array",
          "items": { "type": "string" }
        },
        "environment": {
          "type": "array",
          "items": { "type": "string" }
        }
      }
    }
  },
  "$defs": {
    "hookMatchers": {
      "type": "array",
      "items": {
        "type": "object",
        "properties": {
          "matcher": { "type": "string" },
          "hooks": {
            "type": "array",
            "items": { "$ref": "#/$defs/hookCommand" }
          }
        },
        "required": ["hooks"]
      }
    },
    "hookCommand": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "type": { "const": "command" },
            "command": { "type": "string" },
            "if": { "type": "string" },
            "shell": { "type": "string", "enum": ["bash", "powershell"] },
            "timeout": { "type": "number", "exclusiveMinimum": 0 },
            "statusMessage": { "type": "string" },
            "once": { "type": "boolean" },
            "async": { "type": "boolean" },
            "asyncRewake": { "type": "boolean" }
          },
          "required": ["type", "command"]
        },
        {
          "type": "object",
          "properties": {
            "type": { "const": "prompt" },
            "prompt": { "type": "string" },
            "if": { "type": "string" },
            "timeout": { "type": "number", "exclusiveMinimum": 0 },
            "model": { "type": "string" },
            "statusMessage": { "type": "string" },
            "once": { "type": "boolean" }
          },
          "required": ["type", "prompt"]
        },
        {
          "type": "object",
          "properties": {
            "type": { "const": "agent" },
            "prompt": { "type": "string" },
            "if": { "type": "string" },
            "timeout": { "type": "number", "exclusiveMinimum": 0 },
            "model": { "type": "string" },
            "statusMessage": { "type": "string" },
            "once": { "type": "boolean" }
          },
          "required": ["type", "prompt"]
        },
        {
          "type": "object",
          "properties": {
            "type": { "const": "http" },
            "url": { "type": "string", "format": "uri" },
            "if": { "type": "string" },
            "timeout": { "type": "number", "exclusiveMinimum": 0 },
            "headers": { "type": "object", "additionalProperties": { "type": "string" } },
            "allowedEnvVars": { "type": "array", "items": { "type": "string" } },
            "statusMessage": { "type": "string" },
            "once": { "type": "boolean" }
          },
          "required": ["type", "url"]
        }
      ]
    },
    "marketplaceSource": {
      "oneOf": [
        {
          "type": "object",
          "properties": {
            "source": { "const": "url" },
            "url": { "type": "string" },
            "headers": { "type": "object", "additionalProperties": { "type": "string" } }
          },
          "required": ["source", "url"]
        },
        {
          "type": "object",
          "properties": {
            "source": { "const": "github" },
            "repo": { "type": "string" },
            "ref": { "type": "string" },
            "path": { "type": "string" },
            "sparsePaths": { "type": "array", "items": { "type": "string" } }
          },
          "required": ["source", "repo"]
        },
        {
          "type": "object",
          "properties": {
            "source": { "const": "git" },
            "url": { "type": "string" },
            "ref": { "type": "string" },
            "path": { "type": "string" },
            "sparsePaths": { "type": "array", "items": { "type": "string" } }
          },
          "required": ["source", "url"]
        },
        {
          "type": "object",
          "properties": {
            "source": { "const": "npm" },
            "package": { "type": "string" }
          },
          "required": ["source", "package"]
        },
        {
          "type": "object",
          "properties": {
            "source": { "const": "file" },
            "path": { "type": "string" }
          },
          "required": ["source", "path"]
        },
        {
          "type": "object",
          "properties": {
            "source": { "const": "directory" },
            "path": { "type": "string" }
          },
          "required": ["source", "path"]
        },
        {
          "type": "object",
          "properties": {
            "source": { "const": "hostPattern" },
            "hostPattern": { "type": "string" }
          },
          "required": ["source", "hostPattern"]
        },
        {
          "type": "object",
          "properties": {
            "source": { "const": "pathPattern" },
            "pathPattern": { "type": "string" }
          },
          "required": ["source", "pathPattern"]
        },
        {
          "type": "object",
          "properties": {
            "source": { "const": "settings" },
            "name": { "type": "string" },
            "plugins": { "type": "array" },
            "owner": { "type": "object" }
          },
          "required": ["source", "name", "plugins"]
        }
      ]
    }
  }
}"##,
    );
    CommandOutput::Schema { json: schema }
}

/// 将 schema 描述本地化为当前语言。
fn localize_schema(schema: &str) -> String {
    let mut result = schema.to_string();
    for &(zh, key) in SCHEMA_DESCRIPTION_MAP {
        if zh.is_empty() || !result.contains(zh) {
            continue;
        }
        result = result.replace(zh, &t(key));
    }
    result
}

/// 中文 schema 描述到 i18n key 的映射。
const SCHEMA_DESCRIPTION_MAP: &[(&str, &str)] = &[
    (
        "PoemAI 项目配置文件 (.poemrc.json) schema",
        "config.schema.projectConfigFile",
    ),
    (
        "语言代码，规范值为 zh-CN 或 en-US，支持 zh/en 等兼容别名",
        "config.schema.languageCode",
    ),
    ("API 配置", "config.schema.apiConfig"),
    (
        "API 格式：anthropic、openai 或 auto",
        "config.schema.apiFormat",
    ),
    ("API provider 名称", "config.schema.apiProviderName"),
    ("API key（敏感字段）", "config.schema.apiKeySensitive"),
    ("模型名称", "config.schema.modelName"),
    ("最大输出 token 数", "config.schema.maxTokens"),
    ("采样温度", "config.schema.temperature"),
    ("top-p 采样参数", "config.schema.topPParam"),
    ("超时时间（毫秒）", "config.schema.timeoutMs"),
    ("重试次数", "config.schema.retryCount"),
    ("代理地址", "config.schema.proxyAddress"),
    (
        "是否自动批准项目 .mcp.json 中的所有 MCP server",
        "config.schema.enableAllProjectMcpServers",
    ),
    (
        ".mcp.json 中已拒绝的 MCP server 名称列表",
        "config.schema.disabledMcpjsonServers",
    ),
    (
        "权限模式：default、plan、acceptEdits、bypassPermissions、dontAsk、auto、ask、yolo",
        "config.schema.permissionMode",
    ),
    (
        "TS ConfigTool 兼容路径，写入 permissions.defaultMode；值集合与 permissionMode 运行时权限模式一致",
        "config.schema.permissionsDefaultModeCompat",
    ),
    ("差异展示工具：auto 或 terminal", "config.schema.diffTool"),
    (
        "自定义 plan 文件目录；相对路径按项目根解析且必须留在项目内",
        "config.schema.plansDirectory",
    ),
    ("UI 模式：tui、web", "config.schema.uiMode"),
    ("是否在启动时自动连接 IDE", "config.schema.autoConnectIde"),
    (
        "是否在 IDE 内运行时自动安装 IDE 扩展",
        "config.schema.autoInstallIdeExtension",
    ),
    (
        "是否已经展示过 IDE auto-connect 确认框",
        "config.schema.hasIdeAutoConnectDialogBeenShown",
    ),
    (
        "是否启用 supported models 的 extended thinking；false 表示禁用，缺失或 true 表示自动启用",
        "config.schema.alwaysThinkingEnabled",
    ),
    (
        "新会话使用的内置回答风格：default、normal、balanced、concise、detailed、verbose、expert、explanatory、learning、friendly、pragmatic、responsive、final-only；自定义或插件风格名称仅保存，不自动加载内容",
        "config.schema.outputStyle",
    ),
    (
        "协作主动程度：low 保留重要决策给用户，medium 自主完成已授权任务，high 主动完成范围内的后续工作；不改变权限模式、授权范围或自动允许发布",
        "config.schema.proactivity",
    ),
    (
        "server-side advisor tool 使用的 advisor model；真实 validateModel/AppState/runtime 仍由后续迁移接入",
        "config.schema.advisorModel",
    ),
    (
        "是否启用 fast mode；Rust 当前保留 settings 数据面和 /fast on/off 写回，不声称完整 FastMode runtime/model switch",
        "config.schema.fastMode",
    ),
    (
        "fast mode 是否每个 session 重新 opt-in，不跨 session 持久化",
        "config.schema.fastModePerSessionOptIn",
    ),
    (
        "主线程使用的 built-in/custom agent 名称",
        "config.schema.agent",
    ),
    (
        "切换 stable channel 时防止降级的最低版本",
        "config.schema.minimumVersion",
    ),
    (
        "managed policy 中追加到 plugin trust warning 的企业文案；真实 installer/UI 展示仍由后续迁移接入",
        "config.schema.pluginTrustMessage",
    ),
    (
        "输出认证值/API key 的 helper 脚本路径或命令；配置层不执行该 helper",
        "config.schema.apiKeyHelper",
    ),
    (
        "输出 AWS credentials export 的 helper 脚本路径或命令；配置层不执行该 helper",
        "config.schema.awsCredentialExport",
    ),
    (
        "刷新 AWS authentication 的 helper 命令；真实刷新 runtime 仍由 auth 层接入",
        "config.schema.awsAuthRefresh",
    ),
    (
        "刷新 GCP authentication 的 helper 命令；真实刷新 runtime 仍由 auth 层接入",
        "config.schema.gcpAuthRefresh",
    ),
    (
        "XAA (SEP-990) IdP non-secret connection 配置；browser login、secret/keychain 与 token refresh 由 MCP/XAA runtime 处理",
        "config.schema.xaaIdp",
    ),
    (
        "SandboxSettingsSchema 数据面；保留 passthrough 字段，真实 SandboxManager/runtime/UI 由沙箱层处理",
        "config.schema.sandboxDataPlane",
    ),
    (
        "按 hook event 分组的 matcher/hook 配置；配置层仅保存和校验 TS HooksSchema 数据面，执行由 hooks runtime 处理",
        "config.schema.hooksDataPlane",
    ),
    (
        "Poem Code session 的环境变量覆盖；按 TS EnvironmentVariablesSchema 将标量值写回为字符串",
        "config.schema.envOverrides",
    ),
    (
        "远程 session 默认环境 ID；写入嵌套 remote.defaultEnvironmentId，并保留 remote 下其它字段",
        "config.schema.remoteDefaultEnvironmentId",
    ),
    (
        "创建 worktree 后从主仓库符号链接到 worktree 的目录列表；写入嵌套 worktree.symlinkDirectories",
        "config.schema.worktreeSymlinkDirectories",
    ),
    (
        "创建 worktree 时使用的 sparse-checkout 路径列表；写入嵌套 worktree.sparsePaths",
        "config.schema.worktreeSparsePaths",
    ),
    (
        "是否显示 detailed debug output；缺失时使用 TS 默认/运行时策略",
        "config.schema.verbose",
    ),
    (
        "首选通知通道；缺失时使用 TS 默认/运行时策略",
        "config.schema.preferredNotifChannel",
    ),
    (
        "键盘绑定模式；缺失时使用 TS 默认/运行时策略",
        "config.schema.editorMode",
    ),
    (
        "队友生成模式；缺失时使用 TS 默认/运行时策略",
        "config.schema.teammateMode",
    ),
    (
        "UI 主题设置；auto 会由运行时按系统深浅色解析",
        "config.schema.theme",
    ),
    (
        "自定义 @ mention 文件建议命令配置；配置层仅保存数据，命令执行和 UI runtime 由后续迁移接入",
        "config.schema.fileSuggestion",
    ),
    (
        "是否启用 voice dictation；真实启用仍需要 VOICE_MODE/OAuth/voice stream/recording/mic gate",
        "config.schema.voiceEnabled",
    ),
    (
        "是否为所有会话启用 Remote Control；缺失或 set default 表示使用 TS bridge feature gate 默认值",
        "config.schema.remoteControlAtStartup",
    ),
    (
        "是否启用 Bash(prompt:...) permission rule 的 AI 分类；TS 仅在 USER_TYPE=ant 时暴露",
        "config.schema.classifierPermissionsEnabled",
    ),
    (
        "Sleep tool 最小 sleep 时长（毫秒）；TS PROACTIVE/KAIROS settings 字段",
        "config.schema.minSleepDurationMs",
    ),
    (
        "Sleep tool 最大 sleep 时长（毫秒）；-1 表示 indefinite sleep",
        "config.schema.maxSleepDurationMs",
    ),
    (
        "是否启用 prompt suggestions；缺失或 true 表示启用，false 表示禁用",
        "config.schema.promptSuggestionEnabled",
    ),
    (
        "plan approval 接受时是否显示 clear context 选项；缺失时按 TS 默认 false",
        "config.schema.showClearContextOnPlanAccept",
    ),
    (
        "Teams/Enterprise channel notifications opt-in；真实 channel runtime 仍需 managed policy 和 MCP channel 支持",
        "config.schema.channelsEnabled",
    ),
    (
        "是否减少或禁用动画，用于无障碍偏好",
        "config.schema.prefersReducedMotion",
    ),
    (
        "是否在 transcript view 展示 thinking summaries；缺失时按 TS 默认 false",
        "config.schema.showThinkingSummaries",
    ),
    (
        "是否以 assistant mode 启动 Poem；真实 custom prompt/brief view/runtime 仍由后续迁移接入",
        "config.schema.assistant",
    ),
    ("assistant 模式展示名", "config.schema.assistantName"),
    (
        "Teams/Enterprise channel plugin allowlist；设置时替换默认 allowlist",
        "config.schema.allowedChannelPlugins",
    ),
    ("默认 transcript view", "config.schema.defaultView"),
    (
        "Poem idle/task complete 时是否向移动端推送；真实推送仍需要 Remote Control/OAuth/push runtime",
        "config.schema.taskCompleteNotifEnabled",
    ),
    (
        "权限提示或问题等待输入时是否向移动端推送；真实推送仍需要 Remote Control/OAuth/push runtime",
        "config.schema.inputNeededNotifEnabled",
    ),
    (
        "是否允许 agent 判断需要时主动向移动端推送；真实推送仍需要 Remote Control/OAuth/push runtime",
        "config.schema.agentPushNotifEnabled",
    ),
    (
        "是否在 context 即将满时自动 compact；缺失时使用 TS 默认/运行时策略",
        "config.schema.autoCompactEnabled",
    ),
    (
        "是否启用 code rewind 的 file checkpointing；缺失时使用 TS 默认/运行时策略",
        "config.schema.fileCheckpointingEnabled",
    ),
    (
        "是否在支持的终端显示 OSC 9;4 progress indicator；缺失时使用 TS 默认/运行时策略",
        "config.schema.terminalProgressBarEnabled",
    ),
    (
        "是否启用 todo/task tracking；缺失时使用 TS 默认/运行时策略",
        "config.schema.todoFeatureEnabled",
    ),
    (
        "是否在响应后显示 turn duration 文案；缺失时使用 TS 默认/运行时策略",
        "config.schema.showTurnDuration",
    ),
    (
        "是否启用 auto memory；缺失时使用 TS 默认语义",
        "config.schema.autoMemoryEnabled",
    ),
    (
        "auto memory 存储目录；支持 ~/ 前缀扩展，projectSettings 中忽略以保持安全",
        "config.schema.autoMemoryDirectory",
    ),
    (
        "是否启用后台 memory consolidation（auto-dream）；显式设置时覆盖 TS server-side/GrowthBook 默认",
        "config.schema.autoDreamEnabled",
    ),
    (
        "是否跳过 WebFetch 域名预检",
        "config.schema.skipWebFetchPreflight",
    ),
    (
        "企业 MCP server allowlist；条目必须且只能包含 serverName、serverCommand 或 serverUrl 之一",
        "config.schema.allowedMcpServers",
    ),
    (
        "企业 MCP server denylist；denylist 优先于 allowlist，条目形状同 allowedMcpServers",
        "config.schema.deniedMcpServers",
    ),
    (
        "SSH remote connection 配置；id/name/sshHost 必填，id 用于跨 settings source 匹配",
        "config.schema.sshConfigs",
    ),
    (
        "仓库额外 marketplace 预注册数据面；settings source 的 key 必须等于 source.name；真实 marketplace cache/install/runtime 仍由后续迁移接入",
        "config.schema.extraKnownMarketplaces",
    ),
    (
        "企业 marketplace source allowlist policy；仅保存/校验配置数据面，不注册 marketplace",
        "config.schema.strictKnownMarketplaces",
    ),
    (
        "企业 marketplace source blocklist policy；仅保存/校验配置数据面，不执行下载",
        "config.schema.blockedMarketplaces",
    ),
    (
        "是否仅使用 managed settings 中的 permission allow/deny/ask 规则；真实 source gate 由权限 runtime 按 policySettings 来源解释",
        "config.schema.allowManagedPermissionRulesOnly",
    ),
    (
        "是否仅从 managed settings 读取 allowedMcpServers policy；用户仍可拒绝服务器",
        "config.schema.allowManagedMcpServersOnly",
    ),
    (
        "managed settings 中锁定非 plugin customization sources；可为 boolean 或 surface 数组",
        "config.schema.strictPluginOnlyCustomization",
    ),
    (
        "自定义 status line 命令配置；配置层仅保存数据，命令执行和 TUI 渲染由 runtime 处理",
        "config.schema.statusLine",
    ),
    (
        "是否禁用 hooks 和 statusLine 执行",
        "config.schema.disableAllHooks",
    ),
    ("input-box ! 命令使用的 shell", "config.schema.defaultShell"),
    (
        "是否只运行 managed settings 中定义的 hooks",
        "config.schema.allowManagedHooksOnly",
    ),
    (
        "HTTP hook URL pattern allowlist，支持 * 通配符",
        "config.schema.allowedHttpHookUrls",
    ),
    (
        "HTTP hook header 插值允许使用的环境变量名列表",
        "config.schema.httpHookAllowedEnvVars",
    ),
    (
        "文件选择器是否遵守 .gitignore；缺失时按 TS 默认 true",
        "config.schema.respectGitignore",
    ),
    (
        "自定义 commit/PR attribution 文案；空字符串表示隐藏对应 attribution",
        "config.schema.attribution",
    ),
    (
        "Deprecated attribution 兼容开关；缺失时按 TS 默认 true",
        "config.schema.includeCoAuthoredBy",
    ),
    (
        "是否在系统提示中包含内置 commit/PR 工作流说明；缺失时按 TS 默认 true",
        "config.schema.includeGitInstructions",
    ),
    (
        "企业 model allowlist；undefined 表示全部可用，空数组表示仅默认 model 可用",
        "config.schema.availableModels",
    ),
    (
        "PoemAI model ID 到 provider-specific model ID 的覆盖映射",
        "config.schema.modelOverrides",
    ),
    ("强制 OAuth 登录方式", "config.schema.forceLoginMethod"),
    ("是否显示 spinner tips", "config.schema.spinnerTipsEnabled"),
    (
        "自定义 spinner loading verbs；mode=append 追加默认 verbs，mode=replace 替换默认 verbs",
        "config.schema.spinnerVerbs",
    ),
    (
        "自定义 spinner tips；excludeDefault=true 且 tips 非空时只显示自定义 tips",
        "config.schema.spinnerTipsOverride",
    ),
    (
        "是否禁用 diff 语法高亮",
        "config.schema.syntaxHighlightingDisabled",
    ),
    (
        "/rename 是否更新终端 tab title；缺失时按 TS 默认 true",
        "config.schema.terminalTitleFromRename",
    ),
    (
        "持久化 reasoning effort；max 的可用性仍由用户类型和模型能力 runtime 判断",
        "config.schema.effortLevel",
    ),
    (
        "OAuth login 使用的组织 UUID",
        "config.schema.forceLoginOrgUUID",
    ),
    (
        "输出 OpenTelemetry headers 的 helper 脚本路径",
        "config.schema.otelHeadersHelper",
    ),
    ("会话质量反馈出现概率", "config.schema.feedbackSurveyRate"),
    (
        "启动时展示的企业公告列表",
        "config.schema.companyAnnouncements",
    ),
    (
        "自动更新 release channel",
        "config.schema.autoUpdatesChannel",
    ),
    (
        "禁用 poem-cli:// protocol handler 注册",
        "config.schema.disableDeepLinkRegistration",
    ),
    (
        "排除加载的 POEMAI.md glob/绝对路径",
        "config.schema.poemaiMdExcludes",
    ),
    (
        "transcript 保留天数；0 表示完全禁用 session transcript 持久化",
        "config.schema.cleanupPeriodDays",
    ),
    (
        "禁用 auto mode；合法值为 disable",
        "config.schema.disableAutoMode",
    ),
    (
        "是否跳过 dangerous/bypass permissions 提示；运行时仅信任 user/local/flag/policy settings",
        "config.schema.skipDangerousModePermissionPrompt",
    ),
    (
        "是否跳过 auto mode opt-in 提示；运行时仅信任 user/local/flag/policy settings",
        "config.schema.skipAutoPermissionPrompt",
    ),
    (
        "plan 模式是否使用 auto mode 语义；默认 true，任一可信 source 显式 false 时关闭",
        "config.schema.useAutoModeDuringPlan",
    ),
    (
        "auto mode 分类器提示配置；运行时仅从 user/local/flag/policy settings 聚合",
        "config.schema.autoModeClassifier",
    ),
];

/// 脱敏 API key。
fn redact_secret(value: Option<&str>) -> String {
    match value {
        Some(v) if !v.is_empty() => {
            if v.len() <= 8 {
                "<redacted>".to_string()
            } else {
                format!("{}...{}", &v[..4], &v[v.len() - 4..])
            }
        }
        _ => "<unset>".to_string(),
    }
}

/// 解析 u32 字段。
fn parse_u32_field(key: &str, value: &str) -> Result<u32, ConfigError> {
    value.parse::<u32>().map_err(|_| ConfigError::InvalidField {
        field: key.to_string(),
        reason: t_with_params("config.cannotParseU32", &[("value", value)]),
    })
}

/// 解析 u64 字段。
fn parse_u64_field(key: &str, value: &str) -> Result<u64, ConfigError> {
    value.parse::<u64>().map_err(|_| ConfigError::InvalidField {
        field: key.to_string(),
        reason: t_with_params("config.cannotParseU64", &[("value", value)]),
    })
}

fn parse_i64_min_field(key: &str, value: &str, min: i64) -> Result<i64, ConfigError> {
    let parsed = value
        .parse::<i64>()
        .map_err(|_| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params("config.cannotParseI64", &[("value", value)]),
        })?;
    if parsed < min {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params("config.mustBeGreaterOrEqual", &[("min", &min.to_string())]),
        })
    } else {
        Ok(parsed)
    }
}

/// 解析 f64 字段。
fn parse_f64_field(key: &str, value: &str) -> Result<f64, ConfigError> {
    value.parse::<f64>().map_err(|_| ConfigError::InvalidField {
        field: key.to_string(),
        reason: t_with_params("config.cannotParseF64", &[("value", value)]),
    })
}

fn parse_f64_range_field(key: &str, value: &str, min: f64, max: f64) -> Result<f64, ConfigError> {
    let parsed = parse_f64_field(key, value)?;
    if parsed < min || parsed > max {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params(
                "config.mustBeBetweenMinMax",
                &[("min", &min.to_string()), ("max", &max.to_string())],
            ),
        })
    } else {
        Ok(parsed)
    }
}

/// 解析旧 settings 布尔字段。
fn parse_bool_field(key: &str, value: &str) -> Result<bool, ConfigError> {
    match value {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params("config.cannotParseBool", &[("value", value)]),
        }),
    }
}

fn parse_optional_bool_or_default_field(
    key: &str,
    value: &str,
) -> Result<Option<bool>, ConfigError> {
    if value.trim().eq_ignore_ascii_case("default") {
        Ok(None)
    } else {
        parse_bool_field(key, value).map(Some)
    }
}

fn parse_string_array_config_field(key: &str, value: &str) -> Result<Vec<String>, ConfigError> {
    let parsed = serde_json::from_str::<Vec<String>>(value).map_err(|error| {
        let error = error.to_string();
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params("config.mustBeJsonStringArray", &[("error", error.as_str())]),
        }
    })?;
    if let Some(index) = parsed.iter().position(|item| item.trim().is_empty()) {
        return Err(ConfigError::InvalidField {
            field: format!("{key}.{index}"),
            reason: t("config.serverNameCannotBeEmpty"),
        });
    }
    Ok(parsed)
}

fn json_parse_error_reason(message_key: &str, error: &serde_json::Error) -> String {
    let error = error.to_string();
    t_with_params(message_key, &[("error", error.as_str())])
}

fn parse_string_map_config_field(
    key: &str,
    value: &str,
) -> Result<BTreeMap<String, String>, ConfigError> {
    let parsed = serde_json::from_str::<BTreeMap<String, String>>(value).map_err(|error| {
        let error = error.to_string();
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params(
                "config.mustBeJsonStringObject",
                &[("error", error.as_str())],
            ),
        }
    })?;
    for (entry_key, entry_value) in &parsed {
        if entry_key.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: key.to_string(),
                reason: t("config.keyCannotBeEmpty"),
            });
        }
        if entry_value.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: format!("{key}.{entry_key}"),
                reason: t("config.valueCannotBeEmpty"),
            });
        }
    }
    Ok(parsed)
}

fn parse_env_config_field(key: &str, value: &str) -> Result<BTreeMap<String, String>, ConfigError> {
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        let error = error.to_string();
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params("config.mustBeJsonObject", &[("error", error.as_str())]),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBeJsonObjectSimple"),
        })?;
    let mut result = BTreeMap::new();
    for (entry_key, entry_value) in object {
        if entry_key.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: key.to_string(),
                reason: t("config.keyCannotBeEmpty"),
            });
        }
        let coerced = coerce_env_config_value_to_string(entry_value).ok_or_else(|| {
            ConfigError::InvalidField {
                field: format!("{key}.{entry_key}"),
                reason: t("config.valueMustBeStringNumberBoolOrNull"),
            }
        })?;
        result.insert(entry_key.clone(), coerced);
    }
    Ok(result)
}

fn parse_settings_schema_url_field(key: &str, value: &str) -> Result<Option<String>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    if value == POEM_CODE_SETTINGS_SCHEMA_URL {
        return Ok(Some(value.to_string()));
    }
    Err(ConfigError::InvalidField {
        field: key.to_string(),
        reason: t_with_params(
            "config.mustEqualSchemaUrl",
            &[("url", POEM_CODE_SETTINGS_SCHEMA_URL)],
        ),
    })
}

fn coerce_env_config_value_to_string(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(value) => Some(value.clone()),
        serde_json::Value::Bool(value) => Some(value.to_string()),
        serde_json::Value::Number(value) => Some(value.to_string()),
        serde_json::Value::Null => Some("null".to_string()),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => None,
    }
}

fn parse_plugin_configs_config_field(
    key: &str,
    value: &str,
) -> Result<BTreeMap<String, PluginConfig>, ConfigError> {
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        let error = error.to_string();
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params("config.mustBeJsonObject", &[("error", error.as_str())]),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBeJsonObjectSimple"),
        })?;
    let mut configs = BTreeMap::new();
    for (plugin_id, config_value) in object {
        if plugin_id.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: key.to_string(),
                reason: t("config.pluginIdCannotBeEmpty"),
            });
        }
        let config_object = config_value
            .as_object()
            .ok_or_else(|| ConfigError::InvalidField {
                field: format!("{key}.{plugin_id}"),
                reason: t("config.pluginConfigMustBeObject"),
            })?;
        configs.insert(
            plugin_id.clone(),
            PluginConfig {
                mcp_servers: parse_plugin_config_mcp_servers(key, plugin_id, config_object)?,
                options: parse_plugin_config_options(key, plugin_id, config_object)?,
            },
        );
    }
    Ok(configs)
}

fn parse_enabled_plugins_config_field(
    key: &str,
    value: &str,
) -> Result<BTreeMap<String, serde_json::Value>, ConfigError> {
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        let error = error.to_string();
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params("config.mustBeJsonObject", &[("error", error.as_str())]),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBeJsonObjectSimple"),
        })?;
    let mut plugins = BTreeMap::new();
    for (plugin_id, plugin_value) in object {
        if plugin_id.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: key.to_string(),
                reason: t("config.pluginIdCannotBeEmpty"),
            });
        }
        if !is_enabled_plugin_value_like_ts(plugin_value) {
            return Err(ConfigError::InvalidField {
                field: format!("{key}.{plugin_id}"),
                reason: t("config.valueMustBeBoolOrStringArray"),
            });
        }
        plugins.insert(plugin_id.clone(), plugin_value.clone());
    }
    Ok(plugins)
}

fn is_enabled_plugin_value_like_ts(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Bool(_) => true,
        serde_json::Value::Array(items) => items.iter().all(|item| item.as_str().is_some()),
        serde_json::Value::Null
        | serde_json::Value::Number(_)
        | serde_json::Value::String(_)
        | serde_json::Value::Object(_) => false,
    }
}

fn derive_enabled_plugins_config_list(raw: &BTreeMap<String, serde_json::Value>) -> Vec<String> {
    raw.iter()
        .filter_map(|(plugin_id, plugin_value)| match plugin_value {
            serde_json::Value::Bool(true) => Some(plugin_id.clone()),
            serde_json::Value::Array(items) if !items.is_empty() => Some(plugin_id.clone()),
            _ => None,
        })
        .collect()
}

fn parse_plugin_config_options(
    key: &str,
    plugin_id: &str,
    config_object: &serde_json::Map<String, serde_json::Value>,
) -> Result<BTreeMap<String, serde_json::Value>, ConfigError> {
    let Some(options) = config_object.get("options") else {
        return Ok(BTreeMap::new());
    };
    let object = options
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: format!("{key}.{plugin_id}.options"),
            reason: t("config.optionsMustBeObject"),
        })?;
    parse_plugin_option_record(key, &format!("{plugin_id}.options"), object)
}

fn parse_plugin_config_mcp_servers(
    key: &str,
    plugin_id: &str,
    config_object: &serde_json::Map<String, serde_json::Value>,
) -> Result<BTreeMap<String, BTreeMap<String, serde_json::Value>>, ConfigError> {
    let Some(mcp_servers) = config_object.get("mcpServers") else {
        return Ok(BTreeMap::new());
    };
    let servers = mcp_servers
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: format!("{key}.{plugin_id}.mcpServers"),
            reason: t("config.mcpServersMustBeObject2"),
        })?;
    let mut parsed = BTreeMap::new();
    for (server_name, server_config) in servers {
        if server_name.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: format!("{key}.{plugin_id}.mcpServers"),
                reason: t("config.serverNameCannotBeEmpty"),
            });
        }
        let server_object = server_config
            .as_object()
            .ok_or_else(|| ConfigError::InvalidField {
                field: format!("{key}.{plugin_id}.mcpServers.{server_name}"),
                reason: t("config.serverConfigMustBeObject"),
            })?;
        parsed.insert(
            server_name.clone(),
            parse_plugin_option_record(
                key,
                &format!("{plugin_id}.mcpServers.{server_name}"),
                server_object,
            )?,
        );
    }
    Ok(parsed)
}

fn parse_plugin_option_record(
    key: &str,
    path: &str,
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<BTreeMap<String, serde_json::Value>, ConfigError> {
    let mut values = BTreeMap::new();
    for (option_key, option_value) in object {
        if option_key.trim().is_empty() {
            return Err(ConfigError::InvalidField {
                field: format!("{key}.{path}"),
                reason: t("config.optionKeyCannotBeEmpty"),
            });
        }
        if !is_plugin_config_value_like_ts(option_value) {
            return Err(ConfigError::InvalidField {
                field: format!("{key}.{path}.{option_key}"),
                reason: t("config.valueMustBeStringNumberBoolOrStringArray"),
            });
        }
        values.insert(option_key.clone(), option_value.clone());
    }
    Ok(values)
}

fn is_plugin_config_value_like_ts(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::String(_)
        | serde_json::Value::Number(_)
        | serde_json::Value::Bool(_) => true,
        serde_json::Value::Array(items) => items.iter().all(|item| item.as_str().is_some()),
        serde_json::Value::Null | serde_json::Value::Object(_) => false,
    }
}

fn parse_optional_nonempty_string_config_field(value: &str) -> Option<String> {
    (!value.trim().is_empty()).then(|| value.to_string())
}

fn parse_preferred_notif_channel_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if PREFERRED_NOTIF_CHANNEL_OPTIONS.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params(
                "config.mustBeOneOfNotificationChannels",
                &[("channels", &PREFERRED_NOTIF_CHANNEL_OPTIONS.join(", "))],
            ),
        })
    }
}

fn parse_editor_mode_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if EDITOR_MODE_OPTIONS.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params(
                "config.mustBeOneOfEditorModes",
                &[("modes", &EDITOR_MODE_OPTIONS.join(", "))],
            ),
        })
    }
}

fn parse_teammate_mode_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if TEAMMATE_MODE_OPTIONS.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params(
                "config.mustBeOneOfTeammateModes",
                &[("modes", &TEAMMATE_MODE_OPTIONS.join(", "))],
            ),
        })
    }
}

fn parse_theme_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if THEME_OPTIONS.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params(
                "config.mustBeOneOfThemes",
                &[("themes", &THEME_OPTIONS.join(", "))],
            ),
        })
    }
}

fn parse_default_view_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if DEFAULT_VIEW_OPTIONS.contains(&value) {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t_with_params(
                "config.mustBeOneOfDefaultViews",
                &[("views", &DEFAULT_VIEW_OPTIONS.join(", "))],
            ),
        })
    }
}

fn parse_force_login_method_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if matches!(value, "poemaiai" | "console") {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBePoemaiaiOrConsole"),
        })
    }
}

fn parse_auto_updates_channel_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if matches!(value, "latest" | "stable") {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBeLatestOrStable"),
        })
    }
}

fn parse_effort_level_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if matches!(value, "low" | "medium" | "high" | "max") {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBeLowMediumHighOrMax"),
        })
    }
}

fn parse_disable_deep_link_registration_field(
    key: &str,
    value: &str,
) -> Result<String, ConfigError> {
    if value == "disable" {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBeDisable2"),
        })
    }
}

fn parse_default_shell_field(key: &str, value: &str) -> Result<String, ConfigError> {
    if matches!(value, "bash" | "powershell") {
        Ok(value.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBeBashOrPowershell"),
        })
    }
}

fn parse_allowed_channel_plugins_field(
    key: &str,
    value: &str,
) -> Result<Option<Vec<ChannelPluginAllowlistEntry>>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed =
        serde_json::from_str::<Vec<ChannelPluginAllowlistEntry>>(value).map_err(|error| {
            ConfigError::InvalidField {
                field: key.to_string(),
                reason: json_parse_error_reason(
                    "config.mustBeAllowedChannelPluginsJsonArray",
                    &error,
                ),
            }
        })?;
    if let Some(index) = parsed
        .iter()
        .position(|entry| entry.marketplace.trim().is_empty() || entry.plugin.trim().is_empty())
    {
        return Err(ConfigError::InvalidField {
            field: format!("{key}.{index}"),
            reason: t("config.marketplaceAndPluginCannotBeEmpty"),
        });
    }
    Ok(Some(parsed))
}

fn parse_mcp_server_policy_entries_field(
    key: &str,
    value: &str,
) -> Result<Vec<McpServerPolicyEntry>, ConfigError> {
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.mustBeMcpServerPolicyJsonArray", &error),
        }
    })?;
    parse_mcp_server_policy_entries_value(key, &parsed)
}

fn parse_mcp_server_policy_entries_value(
    key: &str,
    value: &serde_json::Value,
) -> Result<Vec<McpServerPolicyEntry>, ConfigError> {
    let items = value.as_array().ok_or_else(|| ConfigError::InvalidField {
        field: key.to_string(),
        reason: t("config.mustBeArray"),
    })?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| parse_mcp_server_policy_entry(key, index, item))
        .collect()
}

fn parse_mcp_server_policy_entry(
    key: &str,
    index: usize,
    value: &serde_json::Value,
) -> Result<McpServerPolicyEntry, ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: format!("{key}.{index}"),
        reason: t("config.mustBeObject"),
    })?;
    let server_name = object
        .get("serverName")
        .map(|value| parse_policy_server_name(&format!("{key}.{index}.serverName"), value))
        .transpose()?;
    let server_command = object
        .get("serverCommand")
        .map(|value| parse_policy_server_command(&format!("{key}.{index}.serverCommand"), value))
        .transpose()?;
    let server_url = object
        .get("serverUrl")
        .map(|value| parse_policy_server_url(&format!("{key}.{index}.serverUrl"), value))
        .transpose()?;
    let defined =
        server_name.is_some() as u8 + server_command.is_some() as u8 + server_url.is_some() as u8;
    if defined != 1 {
        return Err(ConfigError::InvalidField {
            field: format!("{key}.{index}"),
            reason: t("config.mustContainOnlyOneServerField"),
        });
    }
    Ok(McpServerPolicyEntry {
        server_name,
        server_command,
        server_url,
    })
}

fn parse_ssh_configs_config_field(
    key: &str,
    value: &str,
) -> Result<Vec<SshConfigEntry>, ConfigError> {
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.mustBeSshConfigsJsonArray", &error),
        }
    })?;
    let items = parsed.as_array().ok_or_else(|| ConfigError::InvalidField {
        field: key.to_string(),
        reason: t("config.mustBeArray"),
    })?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| parse_ssh_config_entry_config(key, index, item))
        .collect()
}

fn parse_ssh_config_entry_config(
    key: &str,
    index: usize,
    value: &serde_json::Value,
) -> Result<SshConfigEntry, ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: format!("{key}.{index}"),
        reason: t("config.mustBeObject"),
    })?;
    let id = required_nonempty_string(object, &format!("{key}.{index}.id"), "id")?;
    let name = required_nonempty_string(object, &format!("{key}.{index}.name"), "name")?;
    let ssh_host = required_nonempty_string(object, &format!("{key}.{index}.sshHost"), "sshHost")?;
    let ssh_port = object
        .get("sshPort")
        .map(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().and_then(|port| i64::try_from(port).ok()))
                .ok_or_else(|| ConfigError::InvalidField {
                    field: format!("{key}.{index}.sshPort"),
                    reason: t("config.mustBeInteger"),
                })
        })
        .transpose()?;
    let ssh_identity_file = optional_nonempty_string(
        object,
        &format!("{key}.{index}.sshIdentityFile"),
        "sshIdentityFile",
    )?;
    let start_directory = optional_nonempty_string(
        object,
        &format!("{key}.{index}.startDirectory"),
        "startDirectory",
    )?;

    Ok(SshConfigEntry {
        id,
        name,
        ssh_host,
        ssh_port,
        ssh_identity_file,
        start_directory,
    })
}

fn parse_extra_known_marketplaces_config_field(
    key: &str,
    value: &str,
) -> Result<BTreeMap<String, ExtraKnownMarketplaceEntry>, ConfigError> {
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason(
                "config.mustBeExtraKnownMarketplacesJsonObject",
                &error,
            ),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.mustBeObject"),
        })?;
    object
        .iter()
        .map(|(name, item)| {
            let entry =
                parse_extra_known_marketplace_config_entry(&format!("{key}.{name}"), name, item)?;
            Ok((name.clone(), entry))
        })
        .collect()
}

fn parse_extra_known_marketplace_config_entry(
    field: &str,
    marketplace_key: &str,
    value: &serde_json::Value,
) -> Result<ExtraKnownMarketplaceEntry, ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: field.to_string(),
        reason: t("config.mustBeObject"),
    })?;
    let source = object
        .get("source")
        .ok_or_else(|| ConfigError::InvalidField {
            field: format!("{field}.source"),
            reason: t("config.missingSource"),
        })?;
    let source = parse_marketplace_source_config(&format!("{field}.source"), source)?;
    if let ConfigMarketplaceSource::Settings { name, .. } = &source
        && name != marketplace_key
    {
        return Err(ConfigError::InvalidField {
            field: format!("{field}.source.name"),
            reason: t_with_params(
                "config.settingsSourceMustEqualMarketplaceKey",
                &[("marketplace_key", &marketplace_key)],
            ),
        });
    }
    Ok(ExtraKnownMarketplaceEntry { source })
}

fn parse_marketplace_sources_config_field(
    key: &str,
    value: &str,
) -> Result<Vec<ConfigMarketplaceSource>, ConfigError> {
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.mustBeMarketplaceSourceJsonArray", &error),
        }
    })?;
    let items = parsed.as_array().ok_or_else(|| ConfigError::InvalidField {
        field: key.to_string(),
        reason: t("config.mustBeArray"),
    })?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| parse_marketplace_source_config(&format!("{key}.{index}"), item))
        .collect()
}

fn parse_marketplace_source_config(
    field: &str,
    value: &serde_json::Value,
) -> Result<ConfigMarketplaceSource, ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: field.to_string(),
        reason: t("config.mustBeObject"),
    })?;
    let source = required_nonempty_string(object, &format!("{field}.source"), "source")?;
    match source.as_str() {
        "url" => Ok(ConfigMarketplaceSource::Url {
            url: required_nonempty_string(object, &format!("{field}.url"), "url")?,
            headers: parse_marketplace_headers_config(field, object.get("headers"))?,
        }),
        "github" => Ok(ConfigMarketplaceSource::GitHub {
            repo: required_nonempty_string(object, &format!("{field}.repo"), "repo")?,
            reference: optional_nonempty_string(object, &format!("{field}.ref"), "ref")?,
            path: optional_nonempty_string(object, &format!("{field}.path"), "path")?,
            sparse_paths: parse_optional_string_array_value(
                &format!("{field}.sparsePaths"),
                object.get("sparsePaths"),
            )?,
        }),
        "git" => Ok(ConfigMarketplaceSource::Git {
            url: required_nonempty_string(object, &format!("{field}.url"), "url")?,
            reference: optional_nonempty_string(object, &format!("{field}.ref"), "ref")?,
            path: optional_nonempty_string(object, &format!("{field}.path"), "path")?,
            sparse_paths: parse_optional_string_array_value(
                &format!("{field}.sparsePaths"),
                object.get("sparsePaths"),
            )?,
        }),
        "npm" => Ok(ConfigMarketplaceSource::Npm {
            package: required_nonempty_string(object, &format!("{field}.package"), "package")?,
        }),
        "file" => Ok(ConfigMarketplaceSource::File {
            path: required_nonempty_string(object, &format!("{field}.path"), "path")?,
        }),
        "directory" => Ok(ConfigMarketplaceSource::Directory {
            path: required_nonempty_string(object, &format!("{field}.path"), "path")?,
        }),
        "hostPattern" => Ok(ConfigMarketplaceSource::HostPattern {
            host_pattern: required_nonempty_string(
                object,
                &format!("{field}.hostPattern"),
                "hostPattern",
            )?,
        }),
        "pathPattern" => Ok(ConfigMarketplaceSource::PathPattern {
            path_pattern: required_nonempty_string(
                object,
                &format!("{field}.pathPattern"),
                "pathPattern",
            )?,
        }),
        "settings" => Ok(ConfigMarketplaceSource::Settings {
            name: required_nonempty_string(object, &format!("{field}.name"), "name")?,
            plugins: object
                .get("plugins")
                .map(|plugins| {
                    plugins
                        .as_array()
                        .cloned()
                        .ok_or_else(|| ConfigError::InvalidField {
                            field: format!("{field}.plugins"),
                            reason: t("config.mustBeArray"),
                        })
                })
                .transpose()?
                .unwrap_or_default(),
            owner: object.get("owner").cloned(),
        }),
        _ => Err(ConfigError::InvalidField {
            field: format!("{field}.source"),
            reason: t("config.unknownMarketplaceSource"),
        }),
    }
}

fn parse_marketplace_headers_config(
    field: &str,
    value: Option<&serde_json::Value>,
) -> Result<BTreeMap<String, String>, ConfigError> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: format!("{field}.headers"),
        reason: t("config.mustBeStringObject"),
    })?;
    object
        .iter()
        .map(|(key, value)| {
            value
                .as_str()
                .map(|value| (key.clone(), value.to_string()))
                .ok_or_else(|| ConfigError::InvalidField {
                    field: format!("{field}.headers.{key}"),
                    reason: t("config.mustBeString"),
                })
        })
        .collect()
}

fn parse_optional_string_array_value(
    field: &str,
    value: Option<&serde_json::Value>,
) -> Result<Vec<String>, ConfigError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or_else(|| ConfigError::InvalidField {
        field: field.to_string(),
        reason: t("config.mustBeStringArray"),
    })?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| ConfigError::InvalidField {
                    field: format!("{field}.{index}"),
                    reason: t("config.mustBeString"),
                })
        })
        .collect()
}

fn required_nonempty_string(
    object: &serde_json::Map<String, serde_json::Value>,
    field: &str,
    key: &str,
) -> Result<String, ConfigError> {
    let value = object
        .get(key)
        .and_then(|value| value.as_str())
        .ok_or_else(|| ConfigError::InvalidField {
            field: field.to_string(),
            reason: t("config.mustBeString"),
        })?;
    if value.trim().is_empty() {
        return Err(ConfigError::InvalidField {
            field: field.to_string(),
            reason: t("config.cannotBeEmpty"),
        });
    }
    Ok(value.to_string())
}

fn optional_nonempty_string(
    object: &serde_json::Map<String, serde_json::Value>,
    field: &str,
    key: &str,
) -> Result<Option<String>, ConfigError> {
    let Some(value) = object.get(key) else {
        return Ok(None);
    };
    let value = value.as_str().ok_or_else(|| ConfigError::InvalidField {
        field: field.to_string(),
        reason: t("config.mustBeString"),
    })?;
    Ok((!value.trim().is_empty()).then(|| value.to_string()))
}

fn parse_policy_server_name(field: &str, value: &serde_json::Value) -> Result<String, ConfigError> {
    let name = value.as_str().ok_or_else(|| ConfigError::InvalidField {
        field: field.to_string(),
        reason: t("config.mustBeString"),
    })?;
    if name
        .chars()
        .all(|char| char.is_ascii_alphanumeric() || char == '-' || char == '_')
    {
        Ok(name.to_string())
    } else {
        Err(ConfigError::InvalidField {
            field: field.to_string(),
            reason: t("config.serverNameOnlyAlphanumeric"),
        })
    }
}

fn parse_policy_server_command(
    field: &str,
    value: &serde_json::Value,
) -> Result<Vec<String>, ConfigError> {
    let items = value.as_array().ok_or_else(|| ConfigError::InvalidField {
        field: field.to_string(),
        reason: t("config.mustBeStringArray"),
    })?;
    if items.is_empty() {
        return Err(ConfigError::InvalidField {
            field: field.to_string(),
            reason: t("config.serverCommandAtLeastOneElement"),
        });
    }
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            item.as_str()
                .map(str::to_string)
                .ok_or_else(|| ConfigError::InvalidField {
                    field: format!("{field}.{index}"),
                    reason: t("config.mustBeString"),
                })
        })
        .collect()
}

fn parse_policy_server_url(field: &str, value: &serde_json::Value) -> Result<String, ConfigError> {
    value
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| ConfigError::InvalidField {
            field: field.to_string(),
            reason: t("config.mustBeString"),
        })
}

fn parse_strict_plugin_only_customization_field(
    key: &str,
    value: &str,
) -> Result<Option<StrictPluginOnlyCustomization>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    match value.trim() {
        "true" => return Ok(Some(StrictPluginOnlyCustomization::All(true))),
        "false" => return Ok(Some(StrictPluginOnlyCustomization::All(false))),
        _ => {}
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason(
                "config.mustBeBoolOrCustomizationSurfaceJsonArray",
                &error,
            ),
        }
    })?;
    if let Some(value) = parsed.as_bool() {
        return Ok(Some(StrictPluginOnlyCustomization::All(value)));
    }
    let items = parsed.as_array().ok_or_else(|| ConfigError::InvalidField {
        field: key.to_string(),
        reason: t("config.mustBeBoolOrCustomizationSurfaceJsonArraySimple"),
    })?;
    let surfaces = items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let value = item.as_str().ok_or_else(|| ConfigError::InvalidField {
                field: format!("{key}.{index}"),
                reason: t("config.mustBeString"),
            })?;
            parse_customization_surface(&format!("{key}.{index}"), value)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(StrictPluginOnlyCustomization::Surfaces(surfaces)))
}

fn parse_customization_surface(
    field: &str,
    value: &str,
) -> Result<CustomizationSurface, ConfigError> {
    match value {
        "skills" => Ok(CustomizationSurface::Skills),
        "agents" => Ok(CustomizationSurface::Agents),
        "hooks" => Ok(CustomizationSurface::Hooks),
        "mcp" => Ok(CustomizationSurface::Mcp),
        _ => Err(ConfigError::InvalidField {
            field: field.to_string(),
            reason: t("config.mustBeSkillsAgentsHooksOrMcp"),
        }),
    }
}

fn strict_plugin_only_customization_to_json_string(
    value: &StrictPluginOnlyCustomization,
) -> Result<String, ConfigError> {
    serde_json::to_string(&strict_plugin_only_customization_to_json_value(value)).map_err(|error| {
        ConfigError::InvalidField {
            field: "strictPluginOnlyCustomization".to_string(),
            reason: error.to_string(),
        }
    })
}

fn strict_plugin_only_customization_to_json_value(
    value: &StrictPluginOnlyCustomization,
) -> serde_json::Value {
    match value {
        StrictPluginOnlyCustomization::All(locked) => serde_json::Value::Bool(*locked),
        StrictPluginOnlyCustomization::Surfaces(surfaces) => serde_json::Value::Array(
            surfaces
                .iter()
                .map(|surface| {
                    serde_json::Value::String(customization_surface_name(*surface).to_string())
                })
                .collect(),
        ),
    }
}

fn parse_file_suggestion_config_field(
    key: &str,
    value: &str,
) -> Result<Option<FileSuggestionConfig>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.fileSuggestionMustBeJsonObject", &error),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.fileSuggestionMustBeJsonObjectSimple"),
        })?;
    let kind = object
        .get("type")
        .and_then(|value| value.as_str())
        .ok_or_else(|| ConfigError::InvalidField {
            field: "fileSuggestion.type".to_string(),
            reason: t("config.mustBeCommand"),
        })?;
    if kind != "command" {
        return Err(ConfigError::InvalidField {
            field: "fileSuggestion.type".to_string(),
            reason: t("config.mustBeCommand"),
        });
    }
    let command = object
        .get("command")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ConfigError::InvalidField {
            field: "fileSuggestion.command".to_string(),
            reason: t("config.mustBeNonEmptyString"),
        })?
        .to_string();
    Ok(Some(FileSuggestionConfig {
        kind: "command".to_string(),
        command,
    }))
}

fn file_suggestion_config_to_json_string(
    value: &FileSuggestionConfig,
) -> Result<String, ConfigError> {
    serde_json::to_string(value).map_err(|error| ConfigError::InvalidField {
        field: "fileSuggestion".to_string(),
        reason: error.to_string(),
    })
}

fn parse_attribution_config_field(
    key: &str,
    value: &str,
) -> Result<Option<AttributionConfig>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.attributionMustBeJsonObject", &error),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.attributionMustBeJsonObjectSimple"),
        })?;
    let commit = object
        .get("commit")
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| ConfigError::InvalidField {
                    field: "attribution.commit".to_string(),
                    reason: t("config.mustBeString"),
                })
        })
        .transpose()?;
    let pr = object
        .get("pr")
        .map(|value| {
            value
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| ConfigError::InvalidField {
                    field: "attribution.pr".to_string(),
                    reason: t("config.mustBeString"),
                })
        })
        .transpose()?;
    Ok((commit.is_some() || pr.is_some()).then_some(AttributionConfig { commit, pr }))
}

fn attribution_config_to_json_string(value: &AttributionConfig) -> Result<String, ConfigError> {
    serde_json::to_string(value).map_err(|error| ConfigError::InvalidField {
        field: "attribution".to_string(),
        reason: error.to_string(),
    })
}

fn parse_xaa_idp_config_field(key: &str, value: &str) -> Result<Option<XaaIdpConfig>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.xaaIdpMustBeJsonObject", &error),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.xaaIdpMustBeJsonObjectSimple"),
        })?;
    let issuer = object
        .get("issuer")
        .and_then(|value| value.as_str())
        .filter(|value| is_valid_settings_url(value))
        .ok_or_else(|| ConfigError::InvalidField {
            field: "xaaIdp.issuer".to_string(),
            reason: t("config.mustBeHttpUrl"),
        })?
        .to_string();
    let client_id = object
        .get("clientId")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ConfigError::InvalidField {
            field: "xaaIdp.clientId".to_string(),
            reason: t("config.mustBeNonEmptyString"),
        })?
        .to_string();
    let callback_port = object
        .get("callbackPort")
        .map(|value| {
            value
                .as_u64()
                .filter(|port| (1..=u16::MAX as u64).contains(port))
                .map(|port| port as u16)
                .ok_or_else(|| ConfigError::InvalidField {
                    field: "xaaIdp.callbackPort".to_string(),
                    reason: t("config.mustBePortRange"),
                })
        })
        .transpose()?;

    Ok(Some(XaaIdpConfig {
        issuer,
        client_id,
        callback_port,
    }))
}

fn xaa_idp_config_to_json_string(value: &XaaIdpConfig) -> Result<String, ConfigError> {
    serde_json::to_string(value).map_err(|error| ConfigError::InvalidField {
        field: "xaaIdp".to_string(),
        reason: error.to_string(),
    })
}

fn parse_sandbox_config_field(
    key: &str,
    value: &str,
) -> Result<Option<serde_json::Value>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.sandboxMustBeJsonObject", &error),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.sandboxMustBeJsonObjectSimple"),
        })?;
    validate_sandbox_json_object(object)?;
    Ok(Some(serde_json::Value::Object(object.clone())))
}

fn sandbox_config_to_json_string(value: &serde_json::Value) -> Result<String, ConfigError> {
    serde_json::to_string(value).map_err(|error| ConfigError::InvalidField {
        field: "sandbox".to_string(),
        reason: error.to_string(),
    })
}

fn parse_hooks_config_field(
    key: &str,
    value: &str,
) -> Result<Option<serde_json::Value>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.hooksMustBeJsonObject", &error),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.hooksMustBeJsonObjectSimple"),
        })?;
    validate_hooks_json_object(object)?;
    Ok(Some(serde_json::Value::Object(object.clone())))
}

fn hooks_config_to_json_string(value: &serde_json::Value) -> Result<String, ConfigError> {
    serde_json::to_string(value).map_err(|error| ConfigError::InvalidField {
        field: "hooks".to_string(),
        reason: error.to_string(),
    })
}

fn validate_hooks_json_object(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), ConfigError> {
    for (event, matchers) in object {
        if !is_known_hook_event(event) {
            return Err(ConfigError::InvalidField {
                field: format!("hooks.{event}"),
                reason: t("config.unknownHookEvent"),
            });
        }
        let items = matchers
            .as_array()
            .ok_or_else(|| ConfigError::InvalidField {
                field: format!("hooks.{event}"),
                reason: t("config.mustBeMatcherArray"),
            })?;
        for (matcher_index, matcher) in items.iter().enumerate() {
            validate_hook_matcher_json_value(event, matcher_index, matcher)?;
        }
    }
    Ok(())
}

fn is_known_hook_event(event: &str) -> bool {
    matches!(
        event,
        "PreToolUse"
            | "PostToolUse"
            | "PostToolUseFailure"
            | "Notification"
            | "UserPromptSubmit"
            | "SessionStart"
            | "SessionEnd"
            | "Stop"
            | "StopFailure"
            | "SubagentStart"
            | "SubagentStop"
            | "PreCompact"
            | "PostCompact"
            | "PermissionRequest"
            | "PermissionDenied"
            | "Setup"
            | "TeammateIdle"
            | "TaskCreated"
            | "TaskCompleted"
            | "Elicitation"
            | "ElicitationResult"
            | "ConfigChange"
            | "WorktreeCreate"
            | "WorktreeRemove"
            | "InstructionsLoaded"
            | "CwdChanged"
            | "FileChanged"
    )
}

fn validate_hook_matcher_json_value(
    event: &str,
    matcher_index: usize,
    value: &serde_json::Value,
) -> Result<(), ConfigError> {
    let path = format!("hooks.{event}[{matcher_index}]");
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: path.clone(),
        reason: t("config.matcherMustBeJsonObject"),
    })?;
    if object
        .get("matcher")
        .is_some_and(|value| value.as_str().is_none())
    {
        return Err(ConfigError::InvalidField {
            field: format!("{path}.matcher"),
            reason: t("config.mustBeString"),
        });
    }
    let hooks = object
        .get("hooks")
        .and_then(|value| value.as_array())
        .ok_or_else(|| ConfigError::InvalidField {
            field: format!("{path}.hooks"),
            reason: t("config.mustBeHookArray"),
        })?;
    for (hook_index, hook) in hooks.iter().enumerate() {
        validate_hook_command_json_value(&format!("{path}.hooks[{hook_index}]"), hook)?;
    }
    Ok(())
}

fn validate_hook_command_json_value(
    path: &str,
    value: &serde_json::Value,
) -> Result<(), ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: path.to_string(),
        reason: t("config.hookMustBeJsonObject"),
    })?;
    if let Some(value) = object.get("if") {
        require_json_string(&format!("{path}.if"), value)?;
    }
    if let Some(value) = object.get("timeout")
        && !positive_json_number(value)
    {
        return Err(ConfigError::InvalidField {
            field: format!("{path}.timeout"),
            reason: t("config.mustBePositive"),
        });
    }
    if let Some(value) = object.get("statusMessage") {
        require_json_string(&format!("{path}.statusMessage"), value)?;
    }
    if let Some(value) = object.get("once")
        && !value.is_boolean()
    {
        return Err(ConfigError::InvalidField {
            field: format!("{path}.once"),
            reason: t("config.mustBeBoolean"),
        });
    }
    match object.get("type").and_then(|value| value.as_str()) {
        Some("command") => validate_bash_hook_command_json_object(path, object),
        Some("prompt") | Some("agent") => {
            validate_prompt_like_hook_command_json_object(path, object)
        }
        Some("http") => validate_http_hook_command_json_object(path, object),
        Some(_) => Err(ConfigError::InvalidField {
            field: format!("{path}.type"),
            reason: t("config.mustBeCommandPromptAgentOrHttp"),
        }),
        None => validate_legacy_hook_command_json_object(path, object),
    }
}

fn validate_bash_hook_command_json_object(
    path: &str,
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), ConfigError> {
    require_nonempty_json_string(path, object, "command")?;
    if let Some(value) = object.get("shell") {
        match value.as_str() {
            Some("bash" | "powershell") => {}
            _ => {
                return Err(ConfigError::InvalidField {
                    field: format!("{path}.shell"),
                    reason: t("config.mustBeBashOrPowershell"),
                });
            }
        }
    }
    for key in ["async", "asyncRewake"] {
        if object.get(key).is_some_and(|value| !value.is_boolean()) {
            return Err(ConfigError::InvalidField {
                field: format!("{path}.{key}"),
                reason: t("config.mustBeBoolean"),
            });
        }
    }
    Ok(())
}

fn validate_prompt_like_hook_command_json_object(
    path: &str,
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), ConfigError> {
    require_nonempty_json_string(path, object, "prompt")?;
    if let Some(value) = object.get("model") {
        require_json_string(&format!("{path}.model"), value)?;
    }
    Ok(())
}

fn validate_http_hook_command_json_object(
    path: &str,
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), ConfigError> {
    let url = object
        .get("url")
        .and_then(|value| value.as_str())
        .filter(|value| is_valid_settings_url(value))
        .ok_or_else(|| ConfigError::InvalidField {
            field: format!("{path}.url"),
            reason: t("config.mustBeValidUrl"),
        })?;
    let _ = url;
    if let Some(value) = object.get("headers") {
        validate_string_record_field(&format!("{path}.headers"), value)?;
    }
    if let Some(value) = object.get("allowedEnvVars") {
        validate_string_array_field(&format!("{path}.allowedEnvVars"), value)?;
    }
    Ok(())
}

fn validate_legacy_hook_command_json_object(
    path: &str,
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), ConfigError> {
    let has_command = object
        .get("command")
        .and_then(|value| value.as_str())
        .is_some_and(|value| !value.trim().is_empty());
    let has_prompt = object
        .get("prompt")
        .and_then(|value| value.as_str())
        .is_some_and(|value| !value.trim().is_empty());
    let has_agent = object
        .get("agent")
        .and_then(|value| value.as_str())
        .is_some();
    let has_http = object
        .get("http")
        .or_else(|| object.get("url"))
        .and_then(|value| value.as_str())
        .is_some_and(is_valid_settings_url);
    let shape_count = [has_command, has_prompt, has_agent, has_http]
        .into_iter()
        .filter(|value| *value)
        .count();
    if shape_count == 1 {
        Ok(())
    } else {
        Err(ConfigError::InvalidField {
            field: path.to_string(),
            reason: t("config.mustContainTypeOrLegacyHook").to_string(),
        })
    }
}

fn positive_json_number(value: &serde_json::Value) -> bool {
    value
        .as_f64()
        .is_some_and(|number| number.is_finite() && number > 0.0)
}

fn require_nonempty_json_string(
    path: &str,
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<(), ConfigError> {
    object
        .get(key)
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .map(|_| ())
        .ok_or_else(|| ConfigError::InvalidField {
            field: format!("{path}.{key}"),
            reason: t("config.mustBeNonEmptyString"),
        })
}

fn require_json_string(path: &str, value: &serde_json::Value) -> Result<(), ConfigError> {
    value
        .as_str()
        .map(|_| ())
        .ok_or_else(|| ConfigError::InvalidField {
            field: path.to_string(),
            reason: t("config.mustBeString"),
        })
}

fn validate_string_record_field(path: &str, value: &serde_json::Value) -> Result<(), ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: path.to_string(),
        reason: t("config.mustBeJsonObjectSimple"),
    })?;
    if object.values().any(|item| item.as_str().is_none()) {
        return Err(ConfigError::InvalidField {
            field: path.to_string(),
            reason: t("config.mustBeStringValueObject"),
        });
    }
    Ok(())
}

fn validate_sandbox_json_object(
    object: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), ConfigError> {
    for key in [
        "enabled",
        "failIfUnavailable",
        "autoAllowBashIfSandboxed",
        "allowUnsandboxedCommands",
        "protectWorkspaceMetadata",
        "enableWeakerNestedSandbox",
        "enableWeakerNetworkIsolation",
    ] {
        if let Some(value) = object.get(key)
            && !value.is_boolean()
        {
            return Err(ConfigError::InvalidField {
                field: format!("sandbox.{key}"),
                reason: t("config.mustBeBoolean"),
            });
        }
    }
    if let Some(value) = object.get("excludedCommands") {
        validate_string_array_field("sandbox.excludedCommands", value)?;
    }
    if let Some(value) = object.get("ignoreViolations") {
        validate_string_array_record_field("sandbox.ignoreViolations", value)?;
    }
    if let Some(value) = object.get("network") {
        validate_sandbox_network_json_object(value)?;
    }
    if let Some(value) = object.get("filesystem") {
        validate_sandbox_filesystem_json_object(value)?;
    }
    if let Some(value) = object.get("ripgrep") {
        validate_sandbox_ripgrep_json_object(value)?;
    }
    Ok(())
}

fn validate_sandbox_network_json_object(value: &serde_json::Value) -> Result<(), ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: "sandbox.network".to_string(),
        reason: t("config.mustBeJsonObjectSimple"),
    })?;
    if let Some(value) = object.get("allowedDomains") {
        validate_string_array_field("sandbox.network.allowedDomains", value)?;
    }
    if let Some(value) = object.get("allowUnixSockets") {
        validate_string_array_field("sandbox.network.allowUnixSockets", value)?;
    }
    for key in [
        "allowManagedDomainsOnly",
        "allowAllUnixSockets",
        "allowLocalBinding",
    ] {
        if let Some(value) = object.get(key)
            && !value.is_boolean()
        {
            return Err(ConfigError::InvalidField {
                field: format!("sandbox.network.{key}"),
                reason: t("config.mustBeBoolean"),
            });
        }
    }
    for key in ["httpProxyPort", "socksProxyPort"] {
        if let Some(value) = object.get(key) {
            let Some(port) = value.as_i64() else {
                return Err(ConfigError::InvalidField {
                    field: format!("sandbox.network.{key}"),
                    reason: t("config.mustBeInteger"),
                });
            };
            if port < 0 {
                return Err(ConfigError::InvalidField {
                    field: format!("sandbox.network.{key}"),
                    reason: t("config.mustBeNonNegativeInteger"),
                });
            }
        }
    }
    Ok(())
}

fn validate_sandbox_filesystem_json_object(value: &serde_json::Value) -> Result<(), ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: "sandbox.filesystem".to_string(),
        reason: t("config.mustBeJsonObjectSimple"),
    })?;
    for key in ["allowWrite", "denyWrite", "denyRead", "allowRead"] {
        if let Some(value) = object.get(key) {
            validate_string_array_field(&format!("sandbox.filesystem.{key}"), value)?;
        }
    }
    if let Some(value) = object.get("allowManagedReadPathsOnly")
        && !value.is_boolean()
    {
        return Err(ConfigError::InvalidField {
            field: "sandbox.filesystem.allowManagedReadPathsOnly".to_string(),
            reason: t("config.mustBeBoolean"),
        });
    }
    Ok(())
}

fn validate_sandbox_ripgrep_json_object(value: &serde_json::Value) -> Result<(), ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: "sandbox.ripgrep".to_string(),
        reason: t("config.mustBeJsonObjectSimple"),
    })?;
    let command = object
        .get("command")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ConfigError::InvalidField {
            field: "sandbox.ripgrep.command".to_string(),
            reason: t("config.mustBeNonEmptyString"),
        })?;
    let _ = command;
    if let Some(value) = object.get("args") {
        validate_string_array_field("sandbox.ripgrep.args", value)?;
    }
    Ok(())
}

fn validate_string_array_record_field(
    path: &str,
    value: &serde_json::Value,
) -> Result<(), ConfigError> {
    let object = value.as_object().ok_or_else(|| ConfigError::InvalidField {
        field: path.to_string(),
        reason: t("config.mustBeJsonObjectSimple"),
    })?;
    for (key, item) in object {
        validate_string_array_field(&format!("{path}.{key}"), item)?;
    }
    Ok(())
}

fn validate_string_array_field(path: &str, value: &serde_json::Value) -> Result<(), ConfigError> {
    let items = value.as_array().ok_or_else(|| ConfigError::InvalidField {
        field: path.to_string(),
        reason: t("config.mustBeStringArray"),
    })?;
    if items.iter().any(|item| item.as_str().is_none()) {
        return Err(ConfigError::InvalidField {
            field: path.to_string(),
            reason: t("config.mustBeStringArray"),
        });
    }
    Ok(())
}

fn is_valid_settings_url(value: &str) -> bool {
    let remainder = value
        .strip_prefix("https://")
        .or_else(|| value.strip_prefix("http://"));
    let Some(remainder) = remainder else {
        return false;
    };
    let host = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    !host.is_empty() && !host.contains(char::is_whitespace)
}

fn parse_status_line_config_field(
    key: &str,
    value: &str,
) -> Result<Option<StatusLineConfig>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<serde_json::Value>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.statusLineMustBeJsonObject", &error),
        }
    })?;
    let object = parsed
        .as_object()
        .ok_or_else(|| ConfigError::InvalidField {
            field: key.to_string(),
            reason: t("config.statusLineMustBeJsonObjectSimple"),
        })?;
    let kind = object
        .get("type")
        .and_then(|value| value.as_str())
        .ok_or_else(|| ConfigError::InvalidField {
            field: "statusLine.type".to_string(),
            reason: t("config.mustBeCommand"),
        })?;
    if kind != "command" {
        return Err(ConfigError::InvalidField {
            field: "statusLine.type".to_string(),
            reason: t("config.mustBeCommand"),
        });
    }
    let command = object
        .get("command")
        .and_then(|value| value.as_str())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| ConfigError::InvalidField {
            field: "statusLine.command".to_string(),
            reason: t("config.mustBeNonEmptyString"),
        })?
        .to_string();
    let padding = object
        .get("padding")
        .map(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|item| item as i64))
                .ok_or_else(|| ConfigError::InvalidField {
                    field: "statusLine.padding".to_string(),
                    reason: t("config.mustBeInteger"),
                })
        })
        .transpose()?;
    Ok(Some(StatusLineConfig {
        kind: "command".to_string(),
        command,
        padding,
    }))
}

fn status_line_config_to_json_string(value: &StatusLineConfig) -> Result<String, ConfigError> {
    serde_json::to_string(value).map_err(|error| ConfigError::InvalidField {
        field: "statusLine".to_string(),
        reason: error.to_string(),
    })
}

fn parse_spinner_verbs_config_field(
    key: &str,
    value: &str,
) -> Result<Option<SpinnerVerbsConfig>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<SpinnerVerbsConfig>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.spinnerVerbsMustBeJsonObject", &error),
        }
    })?;
    if !matches!(parsed.mode.as_str(), "append" | "replace") {
        return Err(ConfigError::InvalidField {
            field: "spinnerVerbs.mode".to_string(),
            reason: t("config.mustBeAppendOrReplace"),
        });
    }
    Ok(Some(parsed))
}

fn parse_spinner_tips_override_config_field(
    key: &str,
    value: &str,
) -> Result<Option<SpinnerTipsOverrideConfig>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<SpinnerTipsOverrideConfig>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.spinnerTipsOverrideMustBeJsonObject", &error),
        }
    })?;
    Ok(Some(parsed))
}

fn spinner_verbs_config_to_json_string(value: &SpinnerVerbsConfig) -> Result<String, ConfigError> {
    serde_json::to_string(value).map_err(|error| ConfigError::InvalidField {
        field: "spinnerVerbs".to_string(),
        reason: error.to_string(),
    })
}

fn spinner_tips_override_config_to_json_string(
    value: &SpinnerTipsOverrideConfig,
) -> Result<String, ConfigError> {
    serde_json::to_string(value).map_err(|error| ConfigError::InvalidField {
        field: "spinnerTipsOverride".to_string(),
        reason: error.to_string(),
    })
}

fn customization_surface_name(surface: CustomizationSurface) -> &'static str {
    match surface {
        CustomizationSurface::Skills => "skills",
        CustomizationSurface::Agents => "agents",
        CustomizationSurface::Hooks => "hooks",
        CustomizationSurface::Mcp => "mcp",
    }
}

fn parse_auto_mode_prompt_config_field(
    key: &str,
    value: &str,
) -> Result<Option<AutoModePromptConfig>, ConfigError> {
    if value.trim().is_empty() {
        return Ok(None);
    }
    let parsed = serde_json::from_str::<AutoModePromptConfig>(value).map_err(|error| {
        ConfigError::InvalidField {
            field: key.to_string(),
            reason: json_parse_error_reason("config.autoModeMustBeJsonObject", &error),
        }
    })?;
    Ok((!parsed.is_empty()).then_some(parsed))
}

fn auto_mode_prompt_config_to_json_string(
    config: &AutoModePromptConfig,
) -> Result<String, ConfigError> {
    serde_json::to_string(config).map_err(|error| ConfigError::InvalidField {
        field: "autoMode".to_string(),
        reason: t_with_params(
            "config.autoModeJsonSerializeFailed",
            &[("error", &error.to_string())],
        ),
    })
}

/// 向 JSON 字符串数组字段追加去重值。
fn append_json_string_array_unique(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &str,
) -> Result<(), ConfigError> {
    let entry = object
        .entry(key.to_string())
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    let Some(array) = entry.as_array_mut() else {
        return Err(ConfigError::InvalidField {
            field: format!("permissions.{key}"),
            reason: t("config.mustBeStringArray"),
        });
    };
    if !array
        .iter()
        .any(|item| item.as_str().is_some_and(|item| item == value))
    {
        array.push(serde_json::Value::String(value.to_string()));
    }
    Ok(())
}

/// 向 JSON 权限规则数组字段追加去重值。
///
/// TS `addPermissionRulesToSettings` 会把已有规则做 parse→serialize 规范化后再
/// 去重，因此 `KillShell` 与 `TaskStop`、`Bash(*)` 与 `Bash` 会视为同一规则。
fn append_json_permission_rule_unique(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &str,
) -> Result<(), ConfigError> {
    let entry = object
        .entry(key.to_string())
        .or_insert_with(|| serde_json::Value::Array(Vec::new()));
    let Some(array) = entry.as_array_mut() else {
        return Err(ConfigError::InvalidField {
            field: format!("permissions.{key}"),
            reason: t("config.mustBeStringArray"),
        });
    };
    let target = canonical_permission_rule_string(value);
    if !array.iter().any(|item| {
        item.as_str()
            .map(canonical_permission_rule_string)
            .as_deref()
            == Some(target.as_str())
    }) {
        array.push(serde_json::Value::String(value.to_string()));
    }
    Ok(())
}

/// 从 JSON 字符串数组字段按原始字符串删除指定值。
fn remove_json_string_array_value_exact(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &str,
) {
    let Some(array) = object.get_mut(key).and_then(|entry| entry.as_array_mut()) else {
        return;
    };
    array.retain(|item| item.as_str() != Some(value));
}

/// 从 JSON 权限规则数组字段删除指定规则。
///
/// TS 删除规则时会先把原始 settings 条目做 parse→serialize 规范化，因此旧工具名
/// 例如 `KillShell` 能和规范名 `TaskStop` 匹配。这里只在权限规则数组使用该逻辑；
/// 路径类数组仍保持精确字符串删除。
fn remove_json_permission_rule_value(
    object: &mut serde_json::Map<String, serde_json::Value>,
    key: &str,
    value: &str,
) {
    let Some(array) = object.get_mut(key).and_then(|entry| entry.as_array_mut()) else {
        return;
    };
    let target = canonical_permission_rule_string(value);
    array.retain(|item| {
        item.as_str()
            .map(canonical_permission_rule_string)
            .as_deref()
            != Some(target.as_str())
    });
}

fn canonical_permission_rule_string(rule: &str) -> String {
    let Some(open_index) = find_first_unescaped_char(rule, '(') else {
        return normalize_legacy_permission_tool_name(rule);
    };
    let Some(close_index) = find_last_unescaped_char(rule, ')') else {
        return normalize_legacy_permission_tool_name(rule);
    };
    if close_index <= open_index || close_index != rule.len().saturating_sub(1) {
        return normalize_legacy_permission_tool_name(rule);
    }
    let tool_name = &rule[..open_index];
    let raw_content = &rule[open_index + 1..close_index];
    if tool_name.is_empty() || raw_content.is_empty() || raw_content == "*" {
        return normalize_legacy_permission_tool_name(if tool_name.is_empty() {
            rule
        } else {
            tool_name
        });
    }
    format!(
        "{}({})",
        normalize_legacy_permission_tool_name(tool_name),
        escape_permission_rule_content(&unescape_permission_rule_content(raw_content))
    )
}

fn normalize_legacy_permission_tool_name(name: &str) -> String {
    match name {
        "Task" => "Agent".to_string(),
        "KillShell" => "TaskStop".to_string(),
        "AgentOutputTool" | "BashOutputTool" => "TaskOutput".to_string(),
        "Brief" => "Brief".to_string(),
        other => other.to_string(),
    }
}

fn escape_permission_rule_content(content: &str) -> String {
    content
        .replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

fn unescape_permission_rule_content(content: &str) -> String {
    content
        .replace("\\(", "(")
        .replace("\\)", ")")
        .replace("\\\\", "\\")
}

fn find_first_unescaped_char(source: &str, target: char) -> Option<usize> {
    source
        .char_indices()
        .find(|(index, ch)| *ch == target && !is_escaped(source, *index))
        .map(|(index, _)| index)
}

fn find_last_unescaped_char(source: &str, target: char) -> Option<usize> {
    source
        .char_indices()
        .rev()
        .find(|(index, ch)| *ch == target && !is_escaped(source, *index))
        .map(|(index, _)| index)
}

fn is_escaped(source: &str, byte_index: usize) -> bool {
    let bytes = source.as_bytes();
    let mut count = 0usize;
    let mut index = byte_index;
    while index > 0 {
        index -= 1;
        if bytes[index] == b'\\' {
            count += 1;
        } else {
            break;
        }
    }
    count % 2 == 1
}

fn read_json_config(config_path: &Path) -> Result<serde_json::Value, ConfigError> {
    read_json_config_unlocked(config_path)
}

fn read_json_config_unlocked(config_path: &Path) -> Result<serde_json::Value, ConfigError> {
    if config_path.is_file() {
        let source = fs::read_to_string(config_path).map_err(|error| ConfigError::Io {
            path: config_path.to_path_buf(),
            reason: error.to_string(),
        })?;
        crate::loader::decode_settings_overlay(&source)
    } else {
        Ok(serde_json::Value::Object(serde_json::Map::new()))
    }
}

fn write_json_config_unlocked(
    config_path: &Path,
    value: &serde_json::Value,
) -> Result<(), ConfigError> {
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).map_err(|error| ConfigError::Io {
            path: parent.to_path_buf(),
            reason: error.to_string(),
        })?;
    }
    backup_config_file(config_path)?;
    let json = serde_json::to_string_pretty(value).map_err(|error| ConfigError::InvalidField {
        field: "json".to_string(),
        reason: json_parse_error_reason("config.jsonSerializeFailed2", &error),
    })?;
    write_text_atomic(config_path, &format!("{json}\n")).map_err(|error| ConfigError::Io {
        path: config_path.to_path_buf(),
        reason: error.to_string(),
    })
}

static ATOMIC_WRITE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_text_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let temp_path = atomic_temp_path(path);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp_path)?;
    if let Err(error) = file
        .write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
    {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    drop(file);
    if let Err(error) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(error);
    }
    Ok(())
}

fn atomic_temp_path(path: &Path) -> PathBuf {
    let counter = ATOMIC_WRITE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let process_id = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("settings.json");
    path.with_file_name(format!(".{file_name}.{process_id}.{counter}.tmp"))
}

fn backup_config_file(config_path: &Path) -> Result<(), ConfigError> {
    if !config_path.is_file() {
        return Ok(());
    }

    let backup_dir = config_backup_dir(config_path);
    fs::create_dir_all(&backup_dir).map_err(|error| ConfigError::Io {
        path: backup_dir.clone(),
        reason: error.to_string(),
    })?;

    let file_name = config_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("settings.json");
    let file_prefix = format!("{file_name}.backup.");
    let mut backups = list_config_backups(&backup_dir, &file_prefix)?;

    const MIN_BACKUP_INTERVAL_MS: u64 = 60_000;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::from_millis(0))
        .as_millis() as u64;
    let should_create_backup = backups
        .first()
        .and_then(|name| name.split(".backup.").last())
        .and_then(|stamp| stamp.parse::<u64>().ok())
        .is_none_or(|stamp| now.saturating_sub(stamp) >= MIN_BACKUP_INTERVAL_MS);

    if should_create_backup {
        let backup_path = backup_dir.join(format!("{file_name}.backup.{now}"));
        fs::copy(config_path, &backup_path).map_err(|error| ConfigError::Io {
            path: backup_path.clone(),
            reason: error.to_string(),
        })?;
        backups = list_config_backups(&backup_dir, &file_prefix)?;
    }

    for backup in backups.iter().skip(5) {
        let backup_path = backup_dir.join(backup);
        let _ = fs::remove_file(backup_path);
    }

    Ok(())
}

fn list_config_backups(backup_dir: &Path, file_prefix: &str) -> Result<Vec<String>, ConfigError> {
    let mut backups = fs::read_dir(backup_dir)
        .map_err(|error| ConfigError::Io {
            path: backup_dir.to_path_buf(),
            reason: error.to_string(),
        })?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with(file_prefix))
        .collect::<Vec<_>>();
    backups.sort_by(|left, right| {
        backup_timestamp(right)
            .cmp(&backup_timestamp(left))
            .then_with(|| right.cmp(left))
    });
    Ok(backups)
}

fn backup_timestamp(name: &str) -> Option<u64> {
    name.split(".backup.").last()?.parse::<u64>().ok()
}

fn config_backup_dir(config_path: &Path) -> PathBuf {
    #[cfg(test)]
    if let Some(path) = TEST_CONFIG_BACKUP_DIR.with(|dir| dir.borrow().clone()) {
        return path;
    }

    if let Some(config_home) =
        std::env::var_os("POEM_CONFIG_DIR").or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
    {
        return PathBuf::from(config_home).join("backups");
    }

    config_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join("backups")
}

struct ConfigFileLock {
    _file: fs::File,
}
impl ConfigFileLock {
    fn acquire(config_path: &Path) -> Result<Self, ConfigError> {
        if let Some(parent) = config_path.parent() {
            fs::create_dir_all(parent).map_err(|error| ConfigError::Io {
                path: parent.into(),
                reason: error.to_string(),
            })?;
        }
        let path = config_lock_path(config_path);
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(ConfigError::Io {
                path,
                reason: "Config lock cannot be a symlink".into(),
            });
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|error| ConfigError::Io {
                path: path.clone(),
                reason: error.to_string(),
            })?;
        let started = std::time::Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Self { _file: file }),
                Err(std::fs::TryLockError::WouldBlock)
                    if started.elapsed() < Duration::from_secs(3) =>
                {
                    std::thread::sleep(Duration::from_millis(5))
                }
                Err(error) => {
                    return Err(ConfigError::Io {
                        path,
                        reason: format!("{}: {error}", t("config.configLockExists")),
                    });
                }
            }
        }
    }
}

fn config_lock_path(config_path: &Path) -> PathBuf {
    let file_name = config_path
        .file_name()
        .map(|name| {
            let mut value = OsString::from(name);
            value.push(".lock");
            value
        })
        .unwrap_or_else(|| OsString::from("settings.json.lock"));
    config_path.with_file_name(file_name)
}

fn update_json_config(
    config_path: &Path,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<(), ConfigError>,
) -> Result<(), ConfigError> {
    update_json_config_with_plugin_intent(config_path, false, update)
}
fn update_json_config_with_plugin_intent(
    config_path: &Path,
    explicit_all: bool,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<(), ConfigError>,
) -> Result<(), ConfigError> {
    let _lock = ConfigFileLock::acquire(config_path)?;
    let mut value = read_json_config_unlocked(config_path)?;
    let Some(root) = value.as_object_mut() else {
        return Err(ConfigError::InvalidField {
            field: "json".to_string(),
            reason: t("config.rootConfigMustBeObject"),
        });
    };
    let auth_state_before = AuthStateSnapshot::from_root(root);
    let plugin_settings_before = root.get("enabledPlugins").cloned();
    let activation_before = crate::plugin_revision::activation_projection(root);
    update(root)?;
    auth_state_before.ensure_not_lost(root)?;
    crate::plugin_revision::changed(
        config_path,
        plugin_settings_before.as_ref(),
        root.get("enabledPlugins"),
        explicit_all,
    )?;
    crate::plugin_revision::activation_changed(
        config_path,
        &activation_before,
        &crate::plugin_revision::activation_projection(root),
    )?;
    write_json_config_unlocked(config_path, &value)
}

/// 使用共享配置锁、备份和认证保留规则，原子地修改 JSON 设置对象。
///
/// GUI、TUI 和 CLI 配置写入器应使用此函数，而不是
/// 实现独立的读-改-写序列。未知字段
/// 除非显式删除，否则会被保留。
pub fn mutate_json_config_atomic(
    config_path: &Path,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<(), ConfigError>,
) -> Result<(), ConfigError> {
    update_json_config(config_path, update)
}

/// A patch that explicitly writes enabledPlugins must declare its intent even
/// when the supplied values equal the current values (ABA protection).
pub fn mutate_json_config_atomic_with_plugin_intent(
    config_path: &Path,
    explicit_all_enabled_plugins: bool,
    update: impl FnOnce(&mut serde_json::Map<String, serde_json::Value>) -> Result<(), ConfigError>,
) -> Result<(), ConfigError> {
    update_json_config_with_plugin_intent(config_path, explicit_all_enabled_plugins, update)
}

pub use crate::plugin_revision::PluginSettingSnapshot;
pub use crate::plugin_revision::{ActivationRevisionSnapshot, read_activation_revision_snapshot};
/// Read selected plugin keys without creating configuration files or lock files.
/// The bounded double read rejects an observed concurrent configuration writer.
pub fn read_plugin_setting_snapshots(
    path: &Path,
    ids: &[String],
) -> Result<Vec<PluginSettingSnapshot>, ConfigError> {
    use std::io::Read;
    let fail = |reason: &str| ConfigError::Io {
        path: path.into(),
        reason: reason.into(),
    };
    if ids.len() > 128 || ids.iter().any(|id| id.len() > 2048) {
        return Err(fail("Plugin setting snapshot key budget exceeded"));
    }
    let read = || -> Result<Vec<u8>, ConfigError> {
        let file = match fs::File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(b"{}".to_vec()),
            Err(error) => return Err(fail(&error.to_string())),
        };
        let mut bytes = Vec::new();
        file.take(4 * 1024 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| fail(&error.to_string()))?;
        if bytes.len() > 4 * 1024 * 1024 {
            return Err(fail("Plugin settings read budget exceeded"));
        }
        Ok(bytes)
    };
    for _ in 0..3 {
        let versions = crate::plugin_revision::Versions::load(path)?;
        let bytes = read()?;
        let mut root: serde_json::Value =
            serde_json::from_slice(&bytes).map_err(|_| fail("Invalid plugin settings JSON"))?;
        if let Some(serde_json::Value::Array(items)) = root.get("enabledPlugins") {
            let mut entries = serde_json::Map::new();
            for item in items {
                let id = item
                    .as_str()
                    .ok_or_else(|| fail("Invalid enabledPlugins array"))?;
                entries.insert(id.into(), true.into());
            }
            root["enabledPlugins"] = entries.into();
        }
        let root = root
            .as_object()
            .ok_or_else(|| fail("Expected settings object"))?;
        let snapshots = ids
            .iter()
            .map(|id| versions.snapshot(root, id))
            .collect::<Result<Vec<_>, _>>()?;
        if versions == crate::plugin_revision::Versions::load(path)? && bytes == read()? {
            return Ok(snapshots);
        }
    }
    Err(fail(
        "Plugin settings changed while capturing authorization",
    ))
}
/// Held across package rollback so a cooperating config writer cannot race
/// between the conflict check and restoration. The lock survives no process.
pub struct PluginSettingGuard {
    path: PathBuf,
    id: String,
    value: serde_json::Value,
    versions: crate::plugin_revision::Versions,
    _lock: ConfigFileLock,
}

/// One configuration lock for an atomic, journalable set of plugin keys.
/// A failed publication poisons the guard: drop it and reacquire before recovery.
pub struct PluginSettingsBatchGuard {
    path: PathBuf,
    ids: std::collections::BTreeSet<String>,
    value: serde_json::Value,
    versions: crate::plugin_revision::Versions,
    poisoned: bool,
    _lock: ConfigFileLock,
}
impl PluginSettingsBatchGuard {
    fn invalid(reason: &str) -> ConfigError {
        ConfigError::InvalidField {
            field: "enabledPlugins batch".into(),
            reason: reason.into(),
        }
    }
    fn valid_value(value: &Option<serde_json::Value>) -> bool {
        value.as_ref().is_none_or(|value| {
            value.is_boolean()
                || value
                    .as_array()
                    .is_some_and(|items| items.iter().all(serde_json::Value::is_string))
        })
    }
    fn ensure_live(&self) -> Result<(), ConfigError> {
        if self.poisoned {
            Err(Self::invalid(
                "Publication failed; reacquire the configuration lock before recovery",
            ))
        } else {
            Ok(())
        }
    }
    fn check_keys<T>(
        &self,
        values: &BTreeMap<String, T>,
        complete: bool,
    ) -> Result<(), ConfigError> {
        if values.len() > 128
            || values.keys().any(|id| !self.ids.contains(id))
            || complete && values.len() != self.ids.len()
        {
            return Err(Self::invalid(
                "Batch keys must match the locked plugin identities",
            ));
        }
        Ok(())
    }
    pub fn lock(path: &Path, ids: &[String]) -> Result<Self, ConfigError> {
        let unique: std::collections::BTreeSet<_> = ids.iter().cloned().collect();
        if ids.is_empty()
            || ids.len() > 128
            || unique.len() != ids.len()
            || ids.iter().any(|id| {
                id.trim().is_empty() || id.len() > 2048 || id.chars().any(char::is_control)
            })
        {
            return Err(Self::invalid(
                "Expected 1..128 unique, bounded plugin identities",
            ));
        }
        let lock = ConfigFileLock::acquire(path)?;
        let value = read_json_config_unlocked(path)?;
        if !value.is_object() {
            return Err(Self::invalid("Expected settings object"));
        }
        let versions = crate::plugin_revision::Versions::load(path)?;
        let guard = Self {
            path: path.into(),
            ids: unique,
            value,
            versions,
            poisoned: false,
            _lock: lock,
        };
        guard.snapshots()?;
        Ok(guard)
    }
    /// Bind journal operations to the same settings file as this held lock.
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn snapshots(&self) -> Result<BTreeMap<String, PluginSettingSnapshot>, ConfigError> {
        self.ensure_live()?;
        self.ids
            .iter()
            .map(|id| {
                self.versions
                    .snapshot(self.value.as_object().unwrap(), id)
                    .map(|snapshot| (id.clone(), snapshot))
            })
            .collect()
    }
    /// Persist this result in the transaction journal before publishing it.
    pub fn prepare(
        &self,
        changes: &BTreeMap<String, Option<serde_json::Value>>,
    ) -> Result<BTreeMap<String, PluginSettingSnapshot>, ConfigError> {
        self.ensure_live()?;
        self.check_keys(changes, false)?;
        if changes.is_empty() || changes.values().any(|value| !Self::valid_value(value)) {
            return Err(Self::invalid(
                "Expected nonempty boolean/string-array plugin patch",
            ));
        }
        Ok(changes
            .iter()
            .map(|(id, value)| {
                (
                    id.clone(),
                    PluginSettingSnapshot {
                        value: value.clone(),
                        token: uuid::Uuid::new_v4().to_string(),
                    },
                )
            })
            .collect())
    }
    /// Validate the complete journal's ownership before changing any package
    /// directories. Revision-first crash windows permit before/owned values, but
    /// an unrelated writer on any key rejects the whole group.
    pub fn verify_owned(
        &self,
        before: &BTreeMap<String, PluginSettingSnapshot>,
        writes: &BTreeMap<String, Vec<PluginSettingSnapshot>>,
    ) -> Result<(), ConfigError> {
        self.ensure_live()?;
        self.check_keys(before, true)?;
        self.check_keys(writes, false)?;
        if before.values().any(|snapshot| {
            !Self::valid_value(&snapshot.value)
                || (snapshot.token != "initial" && uuid::Uuid::parse_str(&snapshot.token).is_err())
        }) || writes.values().any(|items| {
            items.is_empty()
                || items.len() > 128
                || items.iter().any(|snapshot| {
                    uuid::Uuid::parse_str(&snapshot.token).is_err()
                        || !Self::valid_value(&snapshot.value)
                })
        }) {
            return Err(Self::invalid("Invalid journal writer snapshots"));
        }
        let mut tokens = std::collections::BTreeSet::new();
        if writes.values().flatten().any(|snapshot| {
            !tokens.insert(snapshot.token.clone())
                || before
                    .values()
                    .any(|original| original.token == snapshot.token)
        }) {
            return Err(Self::invalid(
                "Journal writer tokens must be fresh and unique",
            ));
        }
        let current = self.snapshots()?;
        for (id, snapshot) in &current {
            let original = &before[id];
            if snapshot == original {
                continue;
            }
            let Some(owned) = writes.get(id) else {
                return Err(Self::invalid(
                    "Plugin settings group conflicts with another writer",
                ));
            };
            if !owned.iter().any(|write| write.token == snapshot.token)
                || !(snapshot.value == original.value
                    || owned.iter().any(|write| write.value == snapshot.value))
            {
                return Err(Self::invalid(
                    "Plugin settings group conflicts with another writer",
                ));
            }
        }
        Ok(())
    }
    pub fn publish_prepared(
        &mut self,
        expected: &BTreeMap<String, PluginSettingSnapshot>,
        next: &BTreeMap<String, PluginSettingSnapshot>,
        after_version: impl FnOnce() -> Result<(), ConfigError>,
    ) -> Result<(), ConfigError> {
        self.ensure_live()?;
        let result = (|| {
            self.check_keys(expected, true)?;
            self.check_keys(next, false)?;
            if next.is_empty()
                || next.values().any(|snapshot| {
                    uuid::Uuid::parse_str(&snapshot.token).is_err()
                        || !Self::valid_value(&snapshot.value)
                })
            {
                return Err(Self::invalid("Invalid prepared plugin batch"));
            }
            let mut tokens = std::collections::BTreeSet::new();
            if next.values().any(|snapshot| {
                !tokens.insert(snapshot.token.clone())
                    || expected
                        .values()
                        .any(|previous| previous.token == snapshot.token)
            }) {
                return Err(Self::invalid(
                    "Prepared plugin writer tokens must be fresh and unique",
                ));
            }
            if &self.snapshots()? != expected {
                return Err(Self::invalid(
                    "Plugin settings batch compare-and-set conflict",
                ));
            }
            let mut updated = self.value.clone();
            let entries = updated
                .as_object_mut()
                .unwrap()
                .entry("enabledPlugins")
                .or_insert_with(|| serde_json::json!({}))
                .as_object_mut()
                .ok_or_else(|| Self::invalid("Expected enabledPlugins object"))?;
            for (id, snapshot) in next {
                if let Some(value) = &snapshot.value {
                    entries.insert(id.clone(), value.clone());
                } else {
                    entries.remove(id);
                }
            }
            for (id, snapshot) in next {
                self.versions.note(&self.path, id, snapshot.token.clone())?;
            }
            self.versions.persist(&self.path)?;
            after_version()?;
            write_json_config_unlocked(&self.path, &updated)?;
            self.value = updated;
            Ok(())
        })();
        if result.is_err() {
            self.poisoned = true;
        }
        result
    }
}
impl PluginSettingGuard {
    pub fn lock(path: &Path, id: &str) -> Result<Self, ConfigError> {
        let lock = ConfigFileLock::acquire(path)?;
        let value = read_json_config_unlocked(path)?;
        if !value.is_object() {
            return Err(ConfigError::InvalidField {
                field: "json".into(),
                reason: "expected config object".into(),
            });
        }
        let versions = crate::plugin_revision::Versions::load(path)?;
        let guard = Self {
            path: path.into(),
            id: id.into(),
            value,
            versions,
            _lock: lock,
        };
        guard.snapshot()?;
        Ok(guard)
    }
    pub fn snapshot(&self) -> Result<PluginSettingSnapshot, ConfigError> {
        self.versions
            .snapshot(self.value.as_object().unwrap(), &self.id)
    }
    pub fn prepare(&self, value: Option<serde_json::Value>) -> PluginSettingSnapshot {
        PluginSettingSnapshot {
            value,
            token: uuid::Uuid::new_v4().to_string(),
        }
    }
    /// Caller must durably record the prepared stamp before publishing it.
    /// The hook permits journal fault tests and commit protocols to observe
    /// the window after ownership is durable but before the config rename.
    pub fn publish_prepared(
        &mut self,
        next: &PluginSettingSnapshot,
        after_version: impl FnOnce() -> Result<(), ConfigError>,
    ) -> Result<(), ConfigError> {
        if uuid::Uuid::parse_str(&next.token).is_err() {
            return Err(ConfigError::InvalidField {
                field: "plugin revision".into(),
                reason: "invalid writer token".into(),
            });
        }
        if next.value.as_ref().is_some_and(|value| {
            !value.is_boolean()
                && !value
                    .as_array()
                    .is_some_and(|items| items.iter().all(serde_json::Value::is_string))
        }) {
            return Err(ConfigError::InvalidField {
                field: "enabledPlugins".into(),
                reason: "expected boolean or string array".into(),
            });
        }
        let mut updated = self.value.clone();
        let entries = updated
            .as_object_mut()
            .unwrap()
            .entry("enabledPlugins")
            .or_insert_with(|| serde_json::json!({}))
            .as_object_mut()
            .ok_or_else(|| ConfigError::InvalidField {
                field: "enabledPlugins".into(),
                reason: "expected object".into(),
            })?;
        if let Some(value) = &next.value {
            entries.insert(self.id.clone(), value.clone());
        } else {
            entries.remove(&self.id);
        }
        self.versions
            .note(&self.path, &self.id, next.token.clone())?;
        self.versions.persist(&self.path)?;
        after_version()?;
        write_json_config_unlocked(&self.path, &updated)?;
        self.value = updated;
        Ok(())
    }
}

#[cfg(test)]
mod plugin_settings_batch_tests {
    use super::*;
    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "poem-plugin-settings-batch-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn config(&self) -> PathBuf {
            self.0.join("settings.json")
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path())
                && self
                    .0
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("poem-plugin-settings-batch-")
            {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
    }
    fn ids() -> Vec<String> {
        vec!["one".into(), "two".into()]
    }
    fn initialize(path: &Path) {
        mutate_json_config_atomic(path, |root| {
            root.insert(
                "enabledPlugins".into(),
                serde_json::json!({"one":true,"two":false,"unrelated":true}),
            );
            root.insert("theme".into(), "dark".into());
            Ok(())
        })
        .unwrap();
    }
    #[test]
    fn batch_plugin_settings_publish_and_owned_restore_preserve_unrelated_keys() {
        let fixture = Fixture::new();
        let path = fixture.config();
        initialize(&path);
        let mut guard = PluginSettingsBatchGuard::lock(&path, &ids()).unwrap();
        let before = guard.snapshots().unwrap();
        let next = guard
            .prepare(&BTreeMap::from([
                ("one".into(), Some(false.into())),
                ("two".into(), Some(true.into())),
            ]))
            .unwrap();
        guard.publish_prepared(&before, &next, || Ok(())).unwrap();
        let writes = next
            .iter()
            .map(|(id, value)| (id.clone(), vec![value.clone()]))
            .collect();
        guard.verify_owned(&before, &writes).unwrap();
        let expected = guard.snapshots().unwrap();
        let restore = guard
            .prepare(
                &before
                    .iter()
                    .map(|(id, snapshot)| (id.clone(), snapshot.value.clone()))
                    .collect(),
            )
            .unwrap();
        guard
            .publish_prepared(&expected, &restore, || Ok(()))
            .unwrap();
        drop(guard);
        let result = read_json_config_unlocked(&path).unwrap();
        assert_eq!(
            result["enabledPlugins"],
            serde_json::json!({"one":true,"two":false,"unrelated":true})
        );
        assert_eq!(result["theme"], "dark");
    }
    #[test]
    fn batch_plugin_settings_revision_first_failure_poison_and_group_conflict() {
        let fixture = Fixture::new();
        let path = fixture.config();
        initialize(&path);
        let mut guard = PluginSettingsBatchGuard::lock(&path, &ids()).unwrap();
        let before = guard.snapshots().unwrap();
        let next = guard
            .prepare(&BTreeMap::from([
                ("one".into(), Some(false.into())),
                ("two".into(), Some(true.into())),
            ]))
            .unwrap();
        assert!(
            guard
                .publish_prepared(&before, &next, || Err(PluginSettingsBatchGuard::invalid(
                    "injected interruption"
                )))
                .is_err()
        );
        assert!(guard.snapshots().is_err());
        assert!(guard.publish_prepared(&before, &next, || Ok(())).is_err());
        drop(guard);
        let writes = next
            .iter()
            .map(|(id, snapshot)| (id.clone(), vec![snapshot.clone()]))
            .collect();
        let guard = PluginSettingsBatchGuard::lock(&path, &ids()).unwrap();
        guard.verify_owned(&before, &writes).unwrap();
        drop(guard);
        mutate_json_config_atomic(&path, |root| {
            root["enabledPlugins"]["two"] = true.into();
            Ok(())
        })
        .unwrap();
        let guard = PluginSettingsBatchGuard::lock(&path, &ids()).unwrap();
        assert!(guard.verify_owned(&before, &writes).is_err());
        assert_eq!(guard.snapshots().unwrap()["one"].value, before["one"].value);
    }
    #[test]
    fn batch_plugin_settings_reject_bad_keys_tokens_and_cas_before_writing() {
        let fixture = Fixture::new();
        let path = fixture.config();
        for bad in [
            vec![],
            vec!["one".into(), "one".into()],
            vec!["bad\nkey".into()],
            vec!["x".into(); 129],
        ] {
            assert!(PluginSettingsBatchGuard::lock(&path, &bad).is_err());
        }
        assert!(!path.exists());
        initialize(&path);
        let original = fs::read(&path).unwrap();
        let mut guard = PluginSettingsBatchGuard::lock(&path, &ids()).unwrap();
        let before = guard.snapshots().unwrap();
        assert!(
            guard
                .prepare(&BTreeMap::from([("other".into(), Some(true.into()))]))
                .is_err()
        );
        let mut next = guard
            .prepare(&BTreeMap::from([("one".into(), Some(false.into()))]))
            .unwrap();
        next.get_mut("one").unwrap().token = "invalid".into();
        assert!(guard.publish_prepared(&before, &next, || Ok(())).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
        drop(guard);
        let mut guard = PluginSettingsBatchGuard::lock(&path, &ids()).unwrap();
        let mut stale = guard.snapshots().unwrap();
        stale.get_mut("one").unwrap().value = Some(false.into());
        let next = guard
            .prepare(&BTreeMap::from([("one".into(), Some(false.into()))]))
            .unwrap();
        assert!(guard.publish_prepared(&stale, &next, || Ok(())).is_err());
        assert_eq!(fs::read(&path).unwrap(), original);
    }
}

#[derive(Debug, Clone, Copy)]
struct AuthStateSnapshot {
    had_oauth_account: bool,
    completed_onboarding: bool,
}

impl AuthStateSnapshot {
    fn from_root(root: &serde_json::Map<String, serde_json::Value>) -> Self {
        Self {
            had_oauth_account: root.contains_key("oauthAccount"),
            completed_onboarding: root
                .get("hasCompletedOnboarding")
                .and_then(serde_json::Value::as_bool)
                == Some(true),
        }
    }

    fn ensure_not_lost(
        self,
        root: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<(), ConfigError> {
        let lost_oauth = self.had_oauth_account && !root.contains_key("oauthAccount");
        let lost_onboarding = self.completed_onboarding
            && root
                .get("hasCompletedOnboarding")
                .and_then(serde_json::Value::as_bool)
                != Some(true);
        if lost_oauth || lost_onboarding {
            return Err(ConfigError::InvalidField {
                field: "authState".to_string(),
                reason: t("config.rejectWriteWouldLoseOauth").to_string(),
            });
        }
        Ok(())
    }
}

fn permissions_object_mut(
    root: &mut serde_json::Map<String, serde_json::Value>,
) -> Result<&mut serde_json::Map<String, serde_json::Value>, ConfigError> {
    let permissions = root
        .entry("permissions".to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    permissions
        .as_object_mut()
        .ok_or_else(|| ConfigError::InvalidField {
            field: "permissions".to_string(),
            reason: t("config.permissionsMustBeObject"),
        })
}

/// 收集配置的所有键值对。
///
/// `config` 是已解析的运行配置；返回值是键值对映射。
/// 敏感字段（api_key）会被脱敏。
pub fn collect_config_entries(config: &ResolvedConfig) -> BTreeMap<String, String> {
    config_keys::CONFIG_KEYS
        .iter()
        .filter_map(|spec| {
            (spec.get)(config)
                .ok()
                .map(|value| (spec.name.to_string(), value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    /// MCP 启停的唯一写路径是 `persist_mcp_server_disabled`：只改 `mcpServers.<name>.disabled`，
    /// 直接落盘到配置文件。每一步都重新从磁盘读取，等价于进程重启后重新加载。
    #[test]
    fn mcp_enable_disable_survives_reload_and_leaves_other_settings_untouched() {
        let root = std::env::temp_dir().join(format!(
            "poem-mcp-toggle-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        std::fs::write(
            &path,
            r#"{"theme":"dark","mcpServers":{"alpha":{"command":"a","args":["x"]},"beta":{"command":"b","disabled":true}}}"#,
        )
        .unwrap();
        let disabled_of = |name: &str| {
            let value: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            value["mcpServers"][name]["disabled"].as_bool()
        };

        persist_mcp_server_disabled(&path, "alpha", true).unwrap();
        assert_eq!(
            disabled_of("alpha"),
            Some(true),
            "disable must be persisted"
        );
        assert_eq!(
            disabled_of("beta"),
            Some(true),
            "other servers are untouched"
        );

        persist_mcp_server_disabled(&path, "beta", false).unwrap();
        assert_eq!(disabled_of("beta"), Some(false), "enable must be persisted");
        assert_eq!(
            disabled_of("alpha"),
            Some(true),
            "earlier disable survives a later write"
        );

        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["theme"], "dark", "unrelated settings are preserved");
        assert_eq!(value["mcpServers"]["alpha"]["command"], "a");
        assert_eq!(
            value["mcpServers"]["alpha"]["args"],
            serde_json::json!(["x"])
        );
        assert!(persist_mcp_server_disabled(&path, "  ", true).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn runtime_preferences_cli_write_and_reset_share_gui_root() {
        let root = std::env::temp_dir().join(format!(
            "poem-runtime-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        let prefs = serde_json::json!({"temporaryDirectory":std::env::temp_dir()});
        config_set(&path, "runtimePreferences", &prefs.to_string()).unwrap();
        let project = read_project_config_file(&path).unwrap();
        assert_eq!(project.legacy_extra["runtimePreferences"], prefs);
        assert!(config_set(&path, "runtimePreferences", r#"{"bashPath":"relative"}"#).is_err());
        let unchanged = read_project_config_file(&path).unwrap();
        assert_eq!(unchanged.legacy_extra["runtimePreferences"], prefs);
        config_reset(&path, "runtimePreferences").unwrap();
        assert!(
            !read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .contains_key("runtimePreferences")
        );
        let resolved = root.canonicalize().unwrap();
        assert!(resolved.starts_with(std::env::temp_dir().canonicalize().unwrap()));
        assert!(
            root.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("poem-runtime-prefs-")
        );
        std::fs::remove_dir_all(resolved).unwrap();
    }

    #[test]
    fn api_aliases_follow_set_and_reset_instead_of_shadowing_new_values() {
        let mut root = serde_json::json!({"api":{"base_url":"https://old.test","baseUrl":"https://legacy.test"},"baseUrl":"https://root.test"}).as_object().unwrap().clone();
        let mut config = ProjectConfig::default();
        config.api.base_url = Some("https://new.test".into());
        super::apply_config_set_json_update(&mut root, "api.base_url", &config).unwrap();
        assert_eq!(root["api"]["base_url"], "https://new.test");
        assert_eq!(root["api"]["baseUrl"], "https://new.test");
        assert_eq!(root["baseUrl"], "https://new.test");
        super::apply_config_reset_json_update(&mut root, "api.base_url").unwrap();
        assert!(root["api"].get("base_url").is_none());
        assert!(root["api"].get("baseUrl").is_none());
        assert!(!root.contains_key("baseUrl"));
    }

    use super::*;
    use crate::{ApiConfig, ProjectConfig, ResolvedConfig};

    fn test_config() -> ResolvedConfig {
        let api = ApiConfig::new("auto").unwrap();
        let project = ProjectConfig::new("zh", api).unwrap();
        ResolvedConfig::new(project, Vec::new())
    }

    #[test]
    fn config_get_known_field() {
        let config = test_config();
        let output = config_get(&config, "language").unwrap();
        assert_eq!(
            output,
            CommandOutput::Value {
                key: "language".to_string(),
                value: "zh-CN".to_string(),
            }
        );
    }

    #[test]
    fn config_get_set_reset_settings_schema_url() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.schema_url = Some(POEM_CODE_SETTINGS_SCHEMA_URL.to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "$schema").unwrap(),
            CommandOutput::Value {
                key: "$schema".to_string(),
                value: POEM_CODE_SETTINGS_SCHEMA_URL.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-schema-url-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        config_set(&config_path, "$schema", POEM_CODE_SETTINGS_SCHEMA_URL).unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.schema_url.as_deref(),
            Some(POEM_CODE_SETTINGS_SCHEMA_URL)
        );
        assert!(!config.legacy_extra.contains_key("$schema"));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(
            source.contains(r#""$schema": "https://json.schemastore.org/poem-code-settings.json""#)
        );

        assert!(config_set(&config_path, "$schema", "https://example.com/schema.json").is_err());

        let reset = config_reset(&config_path, "$schema").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.schema_url, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("$schema"));

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_api_model() {
        let mut api = ApiConfig::new("auto").unwrap();
        api.model = Some("test-model".to_string());
        let project = ProjectConfig::new("zh", api).unwrap();
        let config = ResolvedConfig::new(project, Vec::new());
        let output = config_get(&config, "api.model").unwrap();
        if let CommandOutput::Value { key, value } = output {
            assert_eq!(key, "api.model");
            assert_eq!(value, "test-model");
        } else {
            panic!("expected Value variant");
        }

        let alias_output = config_get(&config, "model").unwrap();
        if let CommandOutput::Value { key, value } = alias_output {
            assert_eq!(key, "api.model");
            assert_eq!(value, "test-model");
        } else {
            panic!("expected Value variant");
        }
    }

    #[test]
    fn config_get_unknown_field_fails() {
        let config = test_config();
        assert!(config_get(&config, "unknown.key").is_err());
    }

    #[test]
    fn config_get_api_key_is_redacted() {
        let mut api = ApiConfig::new("auto").unwrap();
        api.api_key = Some("sk-1234567890abcdef".to_string());
        let project = ProjectConfig::new("zh", api).unwrap();
        let config = ResolvedConfig::new(project, Vec::new());
        let output = config_get(&config, "api.api_key").unwrap();
        if let CommandOutput::Value { value, .. } = output {
            assert!(value.contains("..."));
            assert!(!value.contains("1234567890abcdef"));
        } else {
            panic!("expected Value variant");
        }
    }

    #[test]
    fn config_get_accepts_schema_style_key_aliases() {
        let mut api = ApiConfig::new("auto").unwrap();
        api.base_url = Some("https://api.example.test".to_string());
        api.max_tokens = Some(1234);
        api.top_p = Some(0.5);
        let mut project = ProjectConfig::new("zh", api).unwrap();
        project.permission_mode = "acceptEdits".to_string();
        project.ui_mode = "web".to_string();
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "api.baseUrl").unwrap(),
            CommandOutput::Value {
                key: "api.base_url".to_string(),
                value: "https://api.example.test".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "api.maxTokens").unwrap(),
            CommandOutput::Value {
                key: "api.max_tokens".to_string(),
                value: "1234".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "api.topP").unwrap(),
            CommandOutput::Value {
                key: "api.top_p".to_string(),
                value: "0.5".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "permissionMode").unwrap(),
            CommandOutput::Value {
                key: "permission_mode".to_string(),
                value: "acceptEdits".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "uiMode").unwrap(),
            CommandOutput::Value {
                key: "ui_mode".to_string(),
                value: "web".to_string(),
            }
        );
    }

    #[test]
    fn config_validate_passes() {
        let config = test_config();
        let output = config_validate(&config);
        assert!(matches!(output, CommandOutput::ValidateOk { .. }));
    }

    #[test]
    fn config_validate_reports_unknown_keys_without_logging_values() {
        let mut config = test_config();
        config
            .project
            .legacy_extra
            .insert("permisionMode".into(), serde_json::json!("sensitive-value"));
        let CommandOutput::ValidateFail { errors } = config_validate(&config) else {
            panic!("expected a visible diagnostic");
        };
        assert!(
            errors
                .iter()
                .any(|error| error.contains("permisionMode") && error.contains("permissionMode"))
        );
        assert!(
            errors
                .iter()
                .all(|error| !error.contains("sensitive-value"))
        );
    }

    #[test]
    fn config_validate_fails_on_empty_language() {
        let api = ApiConfig::new("auto").unwrap();
        let mut project = ProjectConfig::new("zh", api).unwrap();
        project.language = String::new();
        let config = ResolvedConfig::new(project, Vec::new());
        let output = config_validate(&config);
        if let CommandOutput::ValidateFail { errors } = output {
            assert!(errors.iter().any(|e| e.contains("language")));
        } else {
            panic!("expected ValidateFail");
        }
    }

    #[test]
    fn config_validate_fails_on_invalid_temperature() {
        let mut api = ApiConfig::new("auto").unwrap();
        api.temperature = Some(5.0);
        let project = ProjectConfig::new("zh", api).unwrap();
        let config = ResolvedConfig::new(project, Vec::new());
        let output = config_validate(&config);
        if let CommandOutput::ValidateFail { errors } = output {
            assert!(errors.iter().any(|e| e.contains("temperature")));
        } else {
            panic!("expected ValidateFail");
        }
    }

    #[test]
    fn config_schema_returns_valid_json() {
        let output = config_schema();
        if let CommandOutput::Schema { json } = output {
            assert!(json.contains("PoemAI"));
            assert!(json.contains("language"));
            assert!(json.contains("api"));
            assert!(json.contains("cleanupPeriodDays"));
            let value: serde_json::Value = serde_json::from_str(&json).unwrap();
            assert_eq!(
                value["properties"]["$schema"]["const"],
                serde_json::json!(POEM_CODE_SETTINGS_SCHEMA_URL)
            );
            assert_eq!(
                value["properties"]["permissionMode"]["enum"],
                serde_json::json!([
                    "default",
                    "plan",
                    "acceptEdits",
                    "bypassPermissions",
                    "dontAsk",
                    "auto",
                    "ask",
                    "yolo"
                ])
            );
            assert_eq!(
                value["properties"]["permissions.defaultMode"]["enum"],
                value["properties"]["permissionMode"]["enum"]
            );
            assert_eq!(
                value["properties"]["enableAllProjectMcpServers"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["disabledMcpjsonServers"]["type"],
                serde_json::json!("array")
            );
            assert_eq!(
                value["properties"]["allowedMcpServers"]["type"],
                serde_json::json!("array")
            );
            assert_eq!(
                value["properties"]["deniedMcpServers"]["type"],
                serde_json::json!("array")
            );
            assert_eq!(
                value["properties"]["sshConfigs"]["items"]["required"],
                serde_json::json!(["id", "name", "sshHost"])
            );
            assert_eq!(
                value["properties"]["extraKnownMarketplaces"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["strictKnownMarketplaces"]["items"]["$ref"],
                serde_json::json!("#/$defs/marketplaceSource")
            );
            assert_eq!(
                value["properties"]["blockedMarketplaces"]["items"]["$ref"],
                serde_json::json!("#/$defs/marketplaceSource")
            );
            assert_eq!(
                value["properties"]["pluginConfigs"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["pluginConfigs"]["additionalProperties"]["properties"]["options"]
                    ["additionalProperties"]["anyOf"][3]["items"]["type"],
                serde_json::json!("string")
            );
            assert_eq!(
                value["properties"]["enabledPlugins"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["enabledPlugins"]["additionalProperties"]["anyOf"][0]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["enabledPlugins"]["additionalProperties"]["anyOf"][1]["items"]
                    ["type"],
                serde_json::json!("string")
            );
            assert_eq!(
                value["$defs"]["marketplaceSource"]["oneOf"][0]["properties"]["source"]["const"],
                serde_json::json!("url")
            );
            assert_eq!(
                value["properties"]["cleanupPeriodDays"]["minimum"],
                serde_json::json!(0)
            );
            assert_eq!(
                value["properties"]["allowManagedPermissionRulesOnly"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["allowManagedMcpServersOnly"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["strictPluginOnlyCustomization"]["oneOf"][0]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["fileSuggestion"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["fileSuggestion"]["properties"]["type"]["const"],
                serde_json::json!("command")
            );
            assert_eq!(
                value["properties"]["fileSuggestion"]["required"],
                serde_json::json!(["type", "command"])
            );
            assert_eq!(
                value["properties"]["sandbox"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["sandbox"]["properties"]["enabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["sandbox"]["properties"]["network"]["properties"]["allowedDomains"]
                    ["items"]["type"],
                serde_json::json!("string")
            );
            assert_eq!(
                value["properties"]["sandbox"]["properties"]["ripgrep"]["required"],
                serde_json::json!(["command"])
            );
            assert_eq!(
                value["properties"]["hooks"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["hooks"]["properties"]["PreToolUse"]["$ref"],
                serde_json::json!("#/$defs/hookMatchers")
            );
            assert_eq!(
                value["$defs"]["hookMatchers"]["items"]["required"],
                serde_json::json!(["hooks"])
            );
            assert_eq!(
                value["$defs"]["hookCommand"]["oneOf"][0]["properties"]["type"]["const"],
                serde_json::json!("command")
            );
            assert_eq!(
                value["$defs"]["hookCommand"]["oneOf"][3]["properties"]["type"]["const"],
                serde_json::json!("http")
            );
            assert_eq!(
                value["properties"]["statusLine"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["statusLine"]["properties"]["type"]["const"],
                serde_json::json!("command")
            );
            assert_eq!(
                value["properties"]["statusLine"]["required"],
                serde_json::json!(["type", "command"])
            );
            assert_eq!(
                value["properties"]["alwaysThinkingEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["env"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["env"]["additionalProperties"]["type"],
                serde_json::json!("string")
            );
            for key in [
                "outputStyle",
                "advisorModel",
                "agent",
                "minimumVersion",
                "pluginTrustMessage",
                "remote.defaultEnvironmentId",
            ] {
                assert_eq!(
                    value["properties"][key]["type"],
                    serde_json::json!("string")
                );
            }
            for key in ["worktree.symlinkDirectories", "worktree.sparsePaths"] {
                assert_eq!(value["properties"][key]["type"], serde_json::json!("array"));
            }
            for key in ["fastMode", "fastModePerSessionOptIn"] {
                assert_eq!(
                    value["properties"][key]["type"],
                    serde_json::json!("boolean")
                );
            }
            assert_eq!(
                value["properties"]["verbose"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["preferredNotifChannel"]["enum"],
                serde_json::json!([
                    "auto",
                    "iterm2",
                    "iterm2_with_bell",
                    "terminal_bell",
                    "kitty",
                    "ghostty",
                    "notifications_disabled"
                ])
            );
            assert_eq!(
                value["properties"]["editorMode"]["enum"],
                serde_json::json!(["normal", "vim"])
            );
            assert_eq!(
                value["properties"]["teammateMode"]["enum"],
                serde_json::json!(["auto", "tmux", "in-process"])
            );
            assert_eq!(
                value["properties"]["theme"]["enum"],
                serde_json::json!([
                    "auto",
                    "dark",
                    "light",
                    "dark-daltonized",
                    "light-daltonized",
                    "dark-ansi",
                    "light-ansi"
                ])
            );
            assert_eq!(
                value["properties"]["voiceEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["remoteControlAtStartup"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["classifierPermissionsEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["minSleepDurationMs"]["minimum"],
                serde_json::json!(0)
            );
            assert_eq!(
                value["properties"]["maxSleepDurationMs"]["minimum"],
                serde_json::json!(-1)
            );
            for key in [
                "promptSuggestionEnabled",
                "showClearContextOnPlanAccept",
                "channelsEnabled",
                "prefersReducedMotion",
                "showThinkingSummaries",
                "disableAllHooks",
                "allowManagedHooksOnly",
                "assistant",
            ] {
                assert_eq!(
                    value["properties"][key]["type"],
                    serde_json::json!("boolean")
                );
            }
            assert_eq!(
                value["properties"]["assistantName"]["type"],
                serde_json::json!("string")
            );
            assert_eq!(
                value["properties"]["allowedChannelPlugins"]["type"],
                serde_json::json!("array")
            );
            assert_eq!(
                value["properties"]["defaultShell"]["enum"],
                serde_json::json!(["bash", "powershell"])
            );
            assert_eq!(
                value["properties"]["allowedHttpHookUrls"]["type"],
                serde_json::json!("array")
            );
            assert_eq!(
                value["properties"]["httpHookAllowedEnvVars"]["type"],
                serde_json::json!("array")
            );
            for key in [
                "respectGitignore",
                "includeCoAuthoredBy",
                "includeGitInstructions",
                "spinnerTipsEnabled",
                "syntaxHighlightingDisabled",
                "terminalTitleFromRename",
            ] {
                assert_eq!(
                    value["properties"][key]["type"],
                    serde_json::json!("boolean")
                );
            }
            assert_eq!(
                value["properties"]["availableModels"]["type"],
                serde_json::json!("array")
            );
            for key in [
                "apiKeyHelper",
                "awsCredentialExport",
                "awsAuthRefresh",
                "gcpAuthRefresh",
            ] {
                assert_eq!(
                    value["properties"][key]["type"],
                    serde_json::json!("string")
                );
            }
            assert_eq!(
                value["properties"]["xaaIdp"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["xaaIdp"]["properties"]["callbackPort"]["minimum"],
                serde_json::json!(1)
            );
            assert_eq!(
                value["properties"]["modelOverrides"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["modelOverrides"]["additionalProperties"]["type"],
                serde_json::json!("string")
            );
            assert_eq!(
                value["properties"]["forceLoginMethod"]["enum"],
                serde_json::json!(["poemaiai", "console"])
            );
            assert_eq!(
                value["properties"]["attribution"]["type"],
                serde_json::json!("object")
            );
            assert_eq!(
                value["properties"]["attribution"]["properties"]["commit"]["type"],
                serde_json::json!("string")
            );
            assert_eq!(
                value["properties"]["effortLevel"]["enum"],
                serde_json::json!(["low", "medium", "high", "max"])
            );
            assert_eq!(
                value["properties"]["spinnerVerbs"]["properties"]["mode"]["enum"],
                serde_json::json!(["append", "replace"])
            );
            assert_eq!(
                value["properties"]["spinnerTipsOverride"]["properties"]["tips"]["type"],
                serde_json::json!("array")
            );
            assert_eq!(
                value["properties"]["feedbackSurveyRate"]["minimum"],
                serde_json::json!(0)
            );
            assert_eq!(
                value["properties"]["feedbackSurveyRate"]["maximum"],
                serde_json::json!(1)
            );
            assert_eq!(
                value["properties"]["autoUpdatesChannel"]["enum"],
                serde_json::json!(["latest", "stable"])
            );
            assert_eq!(
                value["properties"]["disableDeepLinkRegistration"]["enum"],
                serde_json::json!(["disable"])
            );
            assert_eq!(
                value["properties"]["companyAnnouncements"]["type"],
                serde_json::json!("array")
            );
            assert_eq!(
                value["properties"]["poemaiMdExcludes"]["type"],
                serde_json::json!("array")
            );
            assert_eq!(
                value["properties"]["defaultView"]["enum"],
                serde_json::json!(["chat", "transcript"])
            );
            assert_eq!(
                value["properties"]["taskCompleteNotifEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["inputNeededNotifEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["agentPushNotifEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["autoCompactEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["fileCheckpointingEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["terminalProgressBarEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["todoFeatureEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["showTurnDuration"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["autoMemoryEnabled"]["type"],
                serde_json::json!("boolean")
            );
            assert_eq!(
                value["properties"]["autoMemoryDirectory"]["type"],
                serde_json::json!("string")
            );
            assert_eq!(
                value["properties"]["autoDreamEnabled"]["type"],
                serde_json::json!("boolean")
            );
        } else {
            panic!("expected Schema variant");
        }
    }

    #[test]
    fn collect_config_entries_has_all_keys() {
        let config = test_config();
        let entries = collect_config_entries(&config);
        assert!(entries.contains_key("$schema"));
        assert!(entries.contains_key("language"));
        assert!(entries.contains_key("api.format"));
        assert!(entries.contains_key("api.model"));
        assert!(entries.contains_key("permissions.allow"));
        assert!(entries.contains_key("permissions.deny"));
        assert!(entries.contains_key("permissions.defaultMode"));
        assert!(entries.contains_key("enableAllProjectMcpServers"));
        assert!(entries.contains_key("disabledMcpjsonServers"));
        assert!(entries.contains_key("allowedMcpServers"));
        assert!(entries.contains_key("deniedMcpServers"));
        assert!(entries.contains_key("sshConfigs"));
        assert!(entries.contains_key("extraKnownMarketplaces"));
        assert!(entries.contains_key("strictKnownMarketplaces"));
        assert!(entries.contains_key("blockedMarketplaces"));
        assert!(entries.contains_key("pluginConfigs"));
        assert!(entries.contains_key("enabledPlugins"));
        assert!(entries.contains_key("allowManagedPermissionRulesOnly"));
        assert!(entries.contains_key("allowManagedMcpServersOnly"));
        assert!(entries.contains_key("strictPluginOnlyCustomization"));
        assert!(entries.contains_key("hasAcknowledgedCostThreshold"));
        assert!(entries.contains_key("idleReturnDismissed"));
        assert!(entries.contains_key("diffTool"));
        assert!(entries.contains_key("plansDirectory"));
        assert!(entries.contains_key("autoConnectIde"));
        assert!(entries.contains_key("autoInstallIdeExtension"));
        assert!(entries.contains_key("hasIdeAutoConnectDialogBeenShown"));
        assert!(entries.contains_key("alwaysThinkingEnabled"));
        assert!(entries.contains_key("outputStyle"));
        assert!(entries.contains_key("advisorModel"));
        assert!(entries.contains_key("fastMode"));
        assert!(entries.contains_key("fastModePerSessionOptIn"));
        assert!(entries.contains_key("agent"));
        assert!(entries.contains_key("minimumVersion"));
        assert!(entries.contains_key("pluginTrustMessage"));
        assert!(entries.contains_key("apiKeyHelper"));
        assert!(entries.contains_key("awsCredentialExport"));
        assert!(entries.contains_key("awsAuthRefresh"));
        assert!(entries.contains_key("gcpAuthRefresh"));
        assert!(entries.contains_key("xaaIdp"));
        assert!(entries.contains_key("sandbox"));
        assert!(entries.contains_key("hooks"));
        assert!(entries.contains_key("env"));
        assert!(entries.contains_key("remote.defaultEnvironmentId"));
        assert!(entries.contains_key("worktree.symlinkDirectories"));
        assert!(entries.contains_key("worktree.sparsePaths"));
        assert!(entries.contains_key("verbose"));
        assert!(entries.contains_key("preferredNotifChannel"));
        assert!(entries.contains_key("editorMode"));
        assert!(entries.contains_key("teammateMode"));
        assert!(entries.contains_key("theme"));
        assert!(entries.contains_key("fileSuggestion"));
        assert!(entries.contains_key("voiceEnabled"));
        assert!(entries.contains_key("remoteControlAtStartup"));
        assert!(entries.contains_key("classifierPermissionsEnabled"));
        assert!(entries.contains_key("minSleepDurationMs"));
        assert!(entries.contains_key("maxSleepDurationMs"));
        assert!(entries.contains_key("promptSuggestionEnabled"));
        assert!(entries.contains_key("showClearContextOnPlanAccept"));
        assert!(entries.contains_key("channelsEnabled"));
        assert!(entries.contains_key("prefersReducedMotion"));
        assert!(entries.contains_key("showThinkingSummaries"));
        assert!(entries.contains_key("statusLine"));
        assert!(entries.contains_key("disableAllHooks"));
        assert!(entries.contains_key("defaultShell"));
        assert!(entries.contains_key("allowManagedHooksOnly"));
        assert!(entries.contains_key("allowedHttpHookUrls"));
        assert!(entries.contains_key("httpHookAllowedEnvVars"));
        assert!(entries.contains_key("attribution"));
        assert!(entries.contains_key("modelOverrides"));
        assert!(entries.contains_key("spinnerVerbs"));
        assert!(entries.contains_key("spinnerTipsOverride"));
        assert!(entries.contains_key("effortLevel"));
        assert!(entries.contains_key("forceLoginOrgUUID"));
        assert!(entries.contains_key("otelHeadersHelper"));
        assert!(entries.contains_key("feedbackSurveyRate"));
        assert!(entries.contains_key("companyAnnouncements"));
        assert!(entries.contains_key("autoUpdatesChannel"));
        assert!(entries.contains_key("disableDeepLinkRegistration"));
        assert!(entries.contains_key("poemaiMdExcludes"));
        assert!(entries.contains_key("assistant"));
        assert!(entries.contains_key("assistantName"));
        assert!(entries.contains_key("allowedChannelPlugins"));
        assert!(entries.contains_key("defaultView"));
        assert!(entries.contains_key("taskCompleteNotifEnabled"));
        assert!(entries.contains_key("inputNeededNotifEnabled"));
        assert!(entries.contains_key("agentPushNotifEnabled"));
        assert!(entries.contains_key("autoCompactEnabled"));
        assert!(entries.contains_key("fileCheckpointingEnabled"));
        assert!(entries.contains_key("terminalProgressBarEnabled"));
        assert!(entries.contains_key("todoFeatureEnabled"));
        assert!(entries.contains_key("showTurnDuration"));
        assert!(entries.contains_key("autoMemoryEnabled"));
        assert!(entries.contains_key("autoMemoryDirectory"));
        assert!(entries.contains_key("autoDreamEnabled"));
        assert!(entries.contains_key("skipWebFetchPreflight"));
        assert!(entries.contains_key("cleanupPeriodDays"));
        assert!(entries.contains_key("disableAutoMode"));
        assert!(entries.contains_key("skipDangerousModePermissionPrompt"));
        assert!(entries.contains_key("skipAutoPermissionPrompt"));
        assert!(entries.contains_key("useAutoModeDuringPlan"));
        assert!(entries.contains_key("autoMode"));
        assert!(entries.contains_key("permission_mode"));
        assert!(entries.contains_key("ui_mode"));
    }

    #[test]
    fn config_get_and_set_diff_tool() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.diff_tool = "terminal".to_string();
        let config = ResolvedConfig::new(project, Vec::new());
        assert_eq!(
            config_get(&config, "diffTool").unwrap(),
            CommandOutput::Value {
                key: "diffTool".to_string(),
                value: "terminal".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-diff-tool-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "diffTool", "terminal").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.diff_tool, "terminal");
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""diffTool": "terminal""#));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_mcp_project_approval_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.enable_all_project_mcp_servers = Some(false);
        project.disabled_mcpjson_servers = vec!["blocked".to_string()];
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "enableAllProjectMcpServers").unwrap(),
            CommandOutput::Value {
                key: "enableAllProjectMcpServers".to_string(),
                value: "false".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "disabledMcpjsonServers").unwrap(),
            CommandOutput::Value {
                key: "disabledMcpjsonServers".to_string(),
                value: r#"["blocked"]"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-mcp-project-approval-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        assert!(matches!(
            config_set(&config_path, "enableAllProjectMcpServers", "true").unwrap(),
            CommandOutput::SetOk { .. }
        ));
        assert!(matches!(
            config_set(&config_path, "disabledMcpjsonServers", r#"["blocked"]"#).unwrap(),
            CommandOutput::SetOk { .. }
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.enable_all_project_mcp_servers, Some(true));
        assert_eq!(config.disabled_mcpjson_servers, vec!["blocked"]);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""enableAllProjectMcpServers": true"#));
        assert!(source.contains(r#""disabledMcpjsonServers""#));

        assert!(config_set(&config_path, "enableAllProjectMcpServers", "yes").is_err());

        for key in ["enableAllProjectMcpServers", "disabledMcpjsonServers"] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.enable_all_project_mcp_servers, None);
        assert!(config.disabled_mcpjson_servers.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_mcp_policy_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.allowed_mcp_servers = vec![
            McpServerPolicyEntry {
                server_name: Some("safe".to_string()),
                server_command: None,
                server_url: None,
            },
            McpServerPolicyEntry {
                server_name: None,
                server_command: Some(vec!["node".to_string(), "server.js".to_string()]),
                server_url: None,
            },
        ];
        project.denied_mcp_servers = vec![McpServerPolicyEntry {
            server_name: None,
            server_command: None,
            server_url: Some("https://blocked.example/*".to_string()),
        }];
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "allowedMcpServers").unwrap(),
            CommandOutput::Value {
                key: "allowedMcpServers".to_string(),
                value: r#"[{"serverName":"safe"},{"serverCommand":["node","server.js"]}]"#
                    .to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "deniedMcpServers").unwrap(),
            CommandOutput::Value {
                key: "deniedMcpServers".to_string(),
                value: r#"[{"serverUrl":"https://blocked.example/*"}]"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-mcp-policy-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        assert!(matches!(
            config_set(
                &config_path,
                "allowedMcpServers",
                r#"[{"serverName":"safe"},{"serverCommand":["node","server.js"]},{"serverUrl":"https://*.example.com/*"}]"#
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));
        assert!(matches!(
            config_set(
                &config_path,
                "deniedMcpServers",
                r#"[{"serverName":"blocked"}]"#
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.allowed_mcp_servers.len(), 3);
        assert_eq!(config.denied_mcp_servers.len(), 1);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""allowedMcpServers""#));
        assert!(source.contains(r#""deniedMcpServers""#));

        assert!(
            config_set(
                &config_path,
                "allowedMcpServers",
                r#"[{"serverName":"bad name"}]"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "allowedMcpServers",
                r#"[{"serverName":"safe","serverUrl":"https://example.com"}]"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "deniedMcpServers",
                r#"[{"serverCommand":[]}]"#
            )
            .is_err()
        );

        for key in ["allowedMcpServers", "deniedMcpServers"] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.allowed_mcp_servers.is_empty());
        assert!(config.denied_mcp_servers.is_empty());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("allowedMcpServers"));
        assert!(!source.contains("deniedMcpServers"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_ssh_configs_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.ssh_configs = vec![SshConfigEntry {
            id: "prod".to_string(),
            name: "Production".to_string(),
            ssh_host: "deploy@example.com".to_string(),
            ssh_port: Some(2222),
            ssh_identity_file: Some("~/.ssh/prod".to_string()),
            start_directory: Some("~/app".to_string()),
        }];
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "sshConfigs").unwrap(),
            CommandOutput::Value {
                key: "sshConfigs".to_string(),
                value: r#"[{"id":"prod","name":"Production","sshHost":"deploy@example.com","sshPort":2222,"sshIdentityFile":"~/.ssh/prod","startDirectory":"~/app"}]"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-ssh-configs-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        assert!(matches!(
            config_set(
                &config_path,
                "sshConfigs",
                r#"[{"id":"prod","name":"Production","sshHost":"deploy@example.com","sshPort":2222,"sshIdentityFile":"~/.ssh/prod","startDirectory":"~/app"},{"id":"dev","name":"Dev","sshHost":"devbox"}]"#
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.ssh_configs.len(), 2);
        assert_eq!(config.ssh_configs[0].id, "prod");
        assert_eq!(config.ssh_configs[0].ssh_port, Some(2222));
        assert_eq!(config.ssh_configs[1].ssh_host, "devbox");
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""sshConfigs""#));
        assert!(source.contains(r#""sshHost": "deploy@example.com""#));

        assert!(
            config_set(
                &config_path,
                "sshConfigs",
                r#"[{"id":"","name":"Bad","sshHost":"host"}]"#
            )
            .is_err()
        );
        assert!(config_set(&config_path, "sshConfigs", r#"[{"id":"bad","name":"Bad"}]"#).is_err());
        assert!(
            config_set(
                &config_path,
                "sshConfigs",
                r#"[{"id":"bad","name":"Bad","sshHost":"host","sshPort":"22"}]"#
            )
            .is_err()
        );

        assert!(matches!(
            config_reset(&config_path, "sshConfigs").unwrap(),
            CommandOutput::SetOk { .. }
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.ssh_configs.is_empty());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("sshConfigs"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_marketplace_policy_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.extra_known_marketplaces.insert(
            "team-tools".to_string(),
            ExtraKnownMarketplaceEntry {
                source: ConfigMarketplaceSource::Settings {
                    name: "team-tools".to_string(),
                    plugins: vec![serde_json::json!({"name":"formatter","source":"./plugin"})],
                    owner: Some(serde_json::json!({"name":"Team"})),
                },
            },
        );
        project.strict_known_marketplaces = vec![ConfigMarketplaceSource::GitHub {
            repo: "org/market".to_string(),
            reference: Some("main".to_string()),
            path: Some(".poem-plugin/marketplace.json".to_string()),
            sparse_paths: vec![".poem-plugin".to_string(), "plugins".to_string()],
        }];
        project.blocked_marketplaces = vec![ConfigMarketplaceSource::HostPattern {
            host_pattern: "^bad\\.example$".to_string(),
        }];
        let config = ResolvedConfig::new(project, Vec::new());

        assert!(matches!(
            config_get(&config, "extraKnownMarketplaces").unwrap(),
            CommandOutput::Value { value, .. } if value.contains("team-tools")
        ));
        assert!(matches!(
            config_get(&config, "strictKnownMarketplaces").unwrap(),
            CommandOutput::Value { value, .. } if value.contains("org/market")
        ));
        assert!(matches!(
            config_get(&config, "blockedMarketplaces").unwrap(),
            CommandOutput::Value { value, .. } if value.contains("hostPattern")
        ));

        let dir = std::env::temp_dir().join(format!(
            "poem-config-marketplace-policy-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        assert!(matches!(
            config_set(
                &config_path,
                "extraKnownMarketplaces",
                r#"{"team-tools":{"source":{"source":"settings","name":"team-tools","plugins":[{"name":"formatter","source":"./plugin"}],"owner":{"name":"Team"}}},"remote":{"source":{"source":"github","repo":"org/market"}}}"#
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));
        assert!(matches!(
            config_set(
                &config_path,
                "strictKnownMarketplaces",
                r#"[{"source":"github","repo":"org/market","ref":"main","path":".poem-plugin/marketplace.json","sparsePaths":[".poem-plugin","plugins"]},{"source":"pathPattern","pathPattern":"^/opt/approved/"}]"#
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));
        assert!(matches!(
            config_set(
                &config_path,
                "blockedMarketplaces",
                r#"[{"source":"url","url":"https://blocked.example/marketplace.json","headers":{"Authorization":"Bearer token"}},{"source":"npm","package":"@bad/marketplace"}]"#
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.extra_known_marketplaces.len(), 2);
        assert_eq!(config.strict_known_marketplaces.len(), 2);
        assert_eq!(config.blocked_marketplaces.len(), 2);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""extraKnownMarketplaces""#));
        assert!(source.contains(r#""strictKnownMarketplaces""#));
        assert!(source.contains(r#""blockedMarketplaces""#));

        assert!(
            config_set(
                &config_path,
                "extraKnownMarketplaces",
                r#"{"team-tools":{"source":{"source":"settings","name":"other","plugins":[]}}}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "strictKnownMarketplaces",
                r#"[{"source":"github"}]"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "blockedMarketplaces",
                r#"[{"source":"url","url":"https://blocked.example","headers":{"Authorization":1}}]"#
            )
            .is_err()
        );

        for key in [
            "extraKnownMarketplaces",
            "strictKnownMarketplaces",
            "blockedMarketplaces",
        ] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.extra_known_marketplaces.is_empty());
        assert!(config.strict_known_marketplaces.is_empty());
        assert!(config.blocked_marketplaces.is_empty());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("extraKnownMarketplaces"));
        assert!(!source.contains("strictKnownMarketplaces"));
        assert!(!source.contains("blockedMarketplaces"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_cleanup_period_days() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.cleanup_period_days = Some(12);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "cleanupPeriodDays").unwrap(),
            CommandOutput::Value {
                key: "cleanupPeriodDays".to_string(),
                value: "12".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-cleanup-period-days-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "cleanupPeriodDays", "0").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.cleanup_period_days, Some(0));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""cleanupPeriodDays": 0"#));

        let reset = config_reset(&config_path, "cleanupPeriodDays").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.cleanup_period_days, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("cleanupPeriodDays"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_ui_git_login_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.respect_gitignore = Some(false);
        project.include_co_authored_by = Some(false);
        project.include_git_instructions = Some(false);
        project.available_models = Some(vec!["opus".to_string()]);
        project.force_login_method = Some("console".to_string());
        project.spinner_tips_enabled = Some(false);
        project.syntax_highlighting_disabled = Some(true);
        project.terminal_title_from_rename = Some(false);
        project.effort_level = Some("high".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "respectGitignore").unwrap(),
            CommandOutput::Value {
                key: "respectGitignore".to_string(),
                value: "false".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "availableModels").unwrap(),
            CommandOutput::Value {
                key: "availableModels".to_string(),
                value: r#"["opus"]"#.to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "forceLoginMethod").unwrap(),
            CommandOutput::Value {
                key: "forceLoginMethod".to_string(),
                value: "console".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "effortLevel").unwrap(),
            CommandOutput::Value {
                key: "effortLevel".to_string(),
                value: "high".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-ui-git-login-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        for (key, value) in [
            ("respectGitignore", "false"),
            ("includeCoAuthoredBy", "false"),
            ("includeGitInstructions", "false"),
            ("availableModels", r#"["opus","sonnet"]"#),
            ("forceLoginMethod", "console"),
            ("spinnerTipsEnabled", "false"),
            ("syntaxHighlightingDisabled", "true"),
            ("terminalTitleFromRename", "false"),
            ("effortLevel", "max"),
        ] {
            assert!(matches!(
                config_set(&config_path, key, value).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.respect_gitignore, Some(false));
        assert_eq!(config.include_co_authored_by, Some(false));
        assert_eq!(config.include_git_instructions, Some(false));
        assert_eq!(
            config.available_models,
            Some(vec!["opus".to_string(), "sonnet".to_string()])
        );
        assert_eq!(config.force_login_method.as_deref(), Some("console"));
        assert_eq!(config.spinner_tips_enabled, Some(false));
        assert_eq!(config.syntax_highlighting_disabled, Some(true));
        assert_eq!(config.terminal_title_from_rename, Some(false));
        assert_eq!(config.effort_level.as_deref(), Some("max"));

        assert!(config_set(&config_path, "forceLoginMethod", "github").is_err());
        assert!(config_set(&config_path, "effortLevel", "extreme").is_err());
        assert!(config_set(&config_path, "availableModels", r#"[""]"#).is_err());

        for key in [
            "respectGitignore",
            "includeCoAuthoredBy",
            "includeGitInstructions",
            "availableModels",
            "forceLoginMethod",
            "spinnerTipsEnabled",
            "syntaxHighlightingDisabled",
            "terminalTitleFromRename",
            "effortLevel",
        ] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("respectGitignore"));
        assert!(!source.contains("availableModels"));
        assert!(!source.contains("forceLoginMethod"));
        assert!(!source.contains("terminalTitleFromRename"));
        assert!(!source.contains("effortLevel"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_available_models_empty_array_blocks_model_selection_like_ts() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.available_models = Some(Vec::new());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "availableModels").unwrap(),
            CommandOutput::Value {
                key: "availableModels".to_string(),
                value: "[]".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-available-models-empty-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        std::fs::write(
            &config_path,
            r#"{"language":"zh","api":{"format":"auto"},"availableModels":[]}"#,
        )
        .unwrap();
        let read_back = read_project_config_file(&config_path).unwrap();
        assert_eq!(read_back.available_models, Some(Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_model_overrides_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project
            .model_overrides
            .insert("poem-sonnet".to_string(), "provider-sonnet".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "modelOverrides").unwrap(),
            CommandOutput::Value {
                key: "modelOverrides".to_string(),
                value: r#"{"poem-sonnet":"provider-sonnet"}"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-model-overrides-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        assert!(matches!(
            config_set(
                &config_path,
                "modelOverrides",
                r#"{"poem-sonnet":"provider-sonnet","poem-opus":"provider-opus"}"#
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config
                .model_overrides
                .get("poem-sonnet")
                .map(String::as_str),
            Some("provider-sonnet")
        );
        assert_eq!(
            config.model_overrides.get("poem-opus").map(String::as_str),
            Some("provider-opus")
        );
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""modelOverrides""#));
        assert!(source.contains(r#""poem-sonnet": "provider-sonnet""#));

        assert!(config_set(&config_path, "modelOverrides", r#"["bad"]"#).is_err());
        assert!(config_set(&config_path, "modelOverrides", r#"{"poem-bad":""}"#).is_err());

        let reset = config_reset(&config_path, "modelOverrides").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.model_overrides.is_empty());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("modelOverrides"));

        set_test_config_backup_dir(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_plugin_configs_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.plugin_configs.insert(
            "code-tools@team".to_string(),
            PluginConfig {
                options: BTreeMap::from([
                    ("endpoint".to_string(), serde_json::json!("base")),
                    ("labels".to_string(), serde_json::json!(["a", "b"])),
                ]),
                mcp_servers: BTreeMap::from([(
                    "docs".to_string(),
                    BTreeMap::from([("timeout".to_string(), serde_json::json!(30))]),
                )]),
            },
        );
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "pluginConfigs").unwrap(),
            CommandOutput::Value {
                key: "pluginConfigs".to_string(),
                value: r#"{"code-tools@team":{"mcpServers":{"docs":{"timeout":30}},"options":{"endpoint":"base","labels":["a","b"]}}}"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-plugin-configs-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        config_set(
            &config_path,
            "pluginConfigs",
            r#"{"code-tools@team":{"options":{"endpoint":"overlay","count":2,"enabled":true,"labels":["x","y"]},"mcpServers":{"docs":{"timeout":45,"headers":["A","B"]}}}}"#,
        )
        .unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        let plugin_config = config.plugin_configs.get("code-tools@team").unwrap();
        assert_eq!(
            plugin_config.options.get("endpoint"),
            Some(&serde_json::json!("overlay"))
        );
        assert_eq!(
            plugin_config.options.get("count"),
            Some(&serde_json::json!(2))
        );
        assert_eq!(
            plugin_config.options.get("enabled"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            plugin_config.options.get("labels"),
            Some(&serde_json::json!(["x", "y"]))
        );
        assert_eq!(
            plugin_config.mcp_servers["docs"].get("timeout"),
            Some(&serde_json::json!(45))
        );
        assert_eq!(
            plugin_config.mcp_servers["docs"].get("headers"),
            Some(&serde_json::json!(["A", "B"]))
        );
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""pluginConfigs""#));
        assert!(source.contains(r#""code-tools@team""#));

        assert!(config_set(&config_path, "pluginConfigs", r#"[]"#).is_err());
        assert!(config_set(&config_path, "pluginConfigs", r#"{"":{}}"#).is_err());
        assert!(
            config_set(
                &config_path,
                "pluginConfigs",
                r#"{"bad":{"options":{"nested":{"x":1}}}}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "pluginConfigs",
                r#"{"bad":{"options":{"mixed":["x",1]}}}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "pluginConfigs",
                r#"{"bad":{"mcpServers":{"docs":{"token":null}}}}"#
            )
            .is_err()
        );

        let reset = config_reset(&config_path, "pluginConfigs").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("pluginConfigs"));

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_enabled_plugins_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.enabled_plugins_raw.insert(
            "formatter@poemai-tools".to_string(),
            serde_json::json!(true),
        );
        project
            .enabled_plugins_raw
            .insert("blocked@team".to_string(), serde_json::json!(false));
        project
            .enabled_plugins_raw
            .insert("versioned@team".to_string(), serde_json::json!(["^1.2.0"]));
        project.enabled_plugins = derive_enabled_plugins_config_list(&project.enabled_plugins_raw);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "enabledPlugins").unwrap(),
            CommandOutput::Value {
                key: "enabledPlugins".to_string(),
                value: r#"{"blocked@team":false,"formatter@poemai-tools":true,"versioned@team":["^1.2.0"]}"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-enabled-plugins-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        config_set(
            &config_path,
            "enabledPlugins",
            r#"{"formatter@poemai-tools":true,"blocked@team":false,"versioned@team":["^1.2.0"],"empty@team":[]}"#,
        )
        .unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.enabled_plugins_raw.get("formatter@poemai-tools"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(
            config.enabled_plugins_raw.get("blocked@team"),
            Some(&serde_json::json!(false))
        );
        assert_eq!(
            config.enabled_plugins_raw.get("versioned@team"),
            Some(&serde_json::json!(["^1.2.0"]))
        );
        assert_eq!(
            config.enabled_plugins_raw.get("empty@team"),
            Some(&serde_json::json!([]))
        );
        assert_eq!(
            config.enabled_plugins,
            vec![
                "formatter@poemai-tools".to_string(),
                "versioned@team".to_string()
            ]
        );
        assert!(!config.legacy_extra.contains_key("enabledPlugins"));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""enabledPlugins""#));
        assert!(source.contains(r#""formatter@poemai-tools": true"#));

        assert!(config_set(&config_path, "enabledPlugins", r#"[]"#).is_err());
        assert!(config_set(&config_path, "enabledPlugins", r#"{"":true}"#).is_err());
        assert!(config_set(&config_path, "enabledPlugins", r#"{"bad":1}"#).is_err());
        assert!(config_set(&config_path, "enabledPlugins", r#"{"bad":{}}"#).is_err());
        assert!(config_set(&config_path, "enabledPlugins", r#"{"bad":[1]}"#).is_err());
        assert!(config_set(&config_path, "enabledPlugins", r#"{"bad":null}"#).is_err());

        let reset = config_reset(&config_path, "enabledPlugins").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.enabled_plugins_raw.is_empty());
        assert!(config.enabled_plugins.is_empty());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("enabledPlugins"));

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_disabled_skills_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.legacy_extra.insert(
            "disabledSkills".to_string(),
            serde_json::json!(["review", "third-party-skill"]),
        );
        let config = ResolvedConfig::new(project, Vec::new());
        assert_eq!(
            config_get(&config, "disabledSkills").unwrap(),
            CommandOutput::Value {
                key: "disabledSkills".to_string(),
                value: r#"["review","third-party-skill"]"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-disabled-skills-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        config_set(
            &config_path,
            "disabledSkills",
            r#"["review","third-party-skill"]"#,
        )
        .unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.legacy_extra.get("disabledSkills"),
            Some(&serde_json::json!(["review", "third-party-skill"]))
        );
        assert!(config_set(&config_path, "disabledSkills", r#"{"review":true}"#).is_err());
        assert!(config_set(&config_path, "disabledSkills", r#"["review",1]"#).is_err());

        config_reset(&config_path, "disabledSkills").unwrap();
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("disabledSkills"));

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_env_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project
            .env
            .insert("ANTHROPIC_AUTH_TOKEN".to_string(), "token".to_string());
        project
            .env
            .insert("FEATURE_FLAG".to_string(), "true".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "env").unwrap(),
            CommandOutput::Value {
                key: "env".to_string(),
                value: r#"{"ANTHROPIC_AUTH_TOKEN":"token","FEATURE_FLAG":"true"}"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-env-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        assert!(matches!(
            config_set(
                &config_path,
                "env",
                r#"{"ANTHROPIC_AUTH_TOKEN":"token","FEATURE_FLAG":true,"COUNT":3,"EMPTY":null}"#
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.env.get("ANTHROPIC_AUTH_TOKEN").map(String::as_str),
            Some("token")
        );
        assert_eq!(
            config.env.get("FEATURE_FLAG").map(String::as_str),
            Some("true")
        );
        assert_eq!(config.env.get("COUNT").map(String::as_str), Some("3"));
        assert_eq!(config.env.get("EMPTY").map(String::as_str), Some("null"));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""env""#));
        assert!(source.contains(r#""FEATURE_FLAG": "true""#));

        assert!(config_set(&config_path, "env", r#"[]"#).is_err());
        assert!(config_set(&config_path, "env", r#"{"": "x"}"#).is_err());
        assert!(config_set(&config_path, "env", r#"{"BAD": ["x"]}"#).is_err());

        let reset = config_reset(&config_path, "env").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("env"));

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_attribution_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.attribution = Some(AttributionConfig {
            commit: Some("Reviewed-by: Team".to_string()),
            pr: Some(String::new()),
        });
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "attribution").unwrap(),
            CommandOutput::Value {
                key: "attribution".to_string(),
                value: r#"{"commit":"Reviewed-by: Team","pr":""}"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-attribution-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        let result = config_set(
            &config_path,
            "attribution",
            r#"{"commit":"Signed-off-by: Bot","pr":""}"#,
        )
        .unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        let attribution = config.attribution.as_ref().unwrap();
        assert_eq!(attribution.commit.as_deref(), Some("Signed-off-by: Bot"));
        assert_eq!(attribution.pr.as_deref(), Some(""));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""attribution""#));
        assert!(source.contains(r#""commit": "Signed-off-by: Bot""#));

        let reset = config_reset(&config_path, "attribution").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.attribution.is_none());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("attribution"));

        assert!(
            config_set(
                &config_path,
                "attribution",
                r#"{"commit":true,"pr":"text"}"#
            )
            .is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_spinner_customization_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.spinner_verbs = Some(SpinnerVerbsConfig {
            mode: "append".to_string(),
            verbs: vec!["Polishing".to_string()],
        });
        project.spinner_tips_override = Some(SpinnerTipsOverrideConfig {
            exclude_default: Some(true),
            tips: vec!["Use /config schema".to_string()],
        });
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "spinnerVerbs").unwrap(),
            CommandOutput::Value {
                key: "spinnerVerbs".to_string(),
                value: r#"{"mode":"append","verbs":["Polishing"]}"#.to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "spinnerTipsOverride").unwrap(),
            CommandOutput::Value {
                key: "spinnerTipsOverride".to_string(),
                value: r#"{"excludeDefault":true,"tips":["Use /config schema"]}"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-spinner-customization-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));

        config_set(
            &config_path,
            "spinnerVerbs",
            r#"{"mode":"replace","verbs":["Reviewing","Testing"]}"#,
        )
        .unwrap();
        config_set(
            &config_path,
            "spinnerTipsOverride",
            r#"{"excludeDefault":true,"tips":["Custom tip"]}"#,
        )
        .unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.spinner_verbs.as_ref().unwrap().mode, "replace");
        assert_eq!(
            config.spinner_verbs.as_ref().unwrap().verbs,
            vec!["Reviewing", "Testing"]
        );
        assert_eq!(
            config
                .spinner_tips_override
                .as_ref()
                .unwrap()
                .exclude_default,
            Some(true)
        );
        assert_eq!(
            config.spinner_tips_override.as_ref().unwrap().tips,
            vec!["Custom tip"]
        );
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""spinnerVerbs""#));
        assert!(source.contains(r#""spinnerTipsOverride""#));

        assert!(
            config_set(
                &config_path,
                "spinnerVerbs",
                r#"{"mode":"merge","verbs":[]}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "spinnerVerbs",
                r#"{"mode":"append","verbs":[1]}"#
            )
            .is_err()
        );
        assert!(config_set(&config_path, "spinnerTipsOverride", r#"{"tips":[1]}"#).is_err());

        for key in ["spinnerVerbs", "spinnerTipsOverride"] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("spinnerVerbs"));
        assert!(!source.contains("spinnerTipsOverride"));

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_sandbox_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.sandbox = Some(serde_json::json!({
            "enabled": true,
            "enabledPlatforms": ["macos"],
            "network": {"allowedDomains": ["api.poem.ai"]},
            "ripgrep": {"command": "rg", "args": ["--hidden"]}
        }));
        let config = ResolvedConfig::new(project, Vec::new());

        let CommandOutput::Value { key, value } = config_get(&config, "sandbox").unwrap() else {
            panic!("expected configuration value")
        };
        assert_eq!(key, "sandbox");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&value).unwrap(),
            serde_json::json!({"enabled":true,"enabledPlatforms":["macos"],"network":{"allowedDomains":["api.poem.ai"]},"ripgrep":{"args":["--hidden"],"command":"rg"}})
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-sandbox-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));

        config_set(
            &config_path,
            "sandbox",
            r#"{"enabled":true,"enabledPlatforms":["linux"],"network":{"allowedDomains":["example.com"],"allowManagedDomainsOnly":true},"filesystem":{"allowWrite":["tmp"]},"ripgrep":{"command":"rg"}}"#,
        )
        .unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        let sandbox = config.sandbox.as_ref().unwrap();
        assert_eq!(sandbox["enabled"], true);
        assert_eq!(sandbox["enabledPlatforms"], serde_json::json!(["linux"]));
        assert_eq!(
            sandbox["network"]["allowedDomains"],
            serde_json::json!(["example.com"])
        );
        assert_eq!(sandbox["network"]["allowManagedDomainsOnly"], true);
        assert_eq!(sandbox["ripgrep"]["command"], "rg");
        assert!(!config.legacy_extra.contains_key("sandbox"));

        assert!(config_set(&config_path, "sandbox", r#"[]"#).is_err());
        assert!(config_set(&config_path, "sandbox", r#"{"enabled":"yes"}"#).is_err());
        assert!(
            config_set(
                &config_path,
                "sandbox",
                r#"{"network":{"allowedDomains":[1]}}"#
            )
            .is_err()
        );

        let reset = config_reset(&config_path, "sandbox").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("sandbox"));

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_hooks_policy_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.hooks = Some(serde_json::json!({
            "PreToolUse": [
                {
                    "matcher": "Bash(*)",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "printf pre"
                        }
                    ]
                }
            ]
        }));
        let config = ResolvedConfig::new(project, Vec::new());

        let CommandOutput::Value { key, value } = config_get(&config, "hooks").unwrap() else {
            panic!("expected configuration value")
        };
        assert_eq!(key, "hooks");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&value).unwrap(),
            serde_json::json!({"PreToolUse":[{"hooks":[{"command":"printf pre","type":"command"}],"matcher":"Bash(*)"}]})
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-hooks-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));

        config_set(
            &config_path,
            "hooks",
            r#"{"PreToolUse":[{"matcher":"Read(*)","hooks":[{"type":"prompt","prompt":"inspect"}]}],"SessionStart":[{"hooks":[{"type":"http","url":"https://hooks.example.com/start"}]}]}"#,
        )
        .unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        let hooks = config.hooks.as_ref().unwrap();
        assert_eq!(hooks["PreToolUse"][0]["matcher"], "Read(*)");
        assert_eq!(hooks["PreToolUse"][0]["hooks"][0]["type"], "prompt");
        assert_eq!(hooks["SessionStart"][0]["hooks"][0]["type"], "http");
        assert_eq!(
            hooks["SessionStart"][0]["hooks"][0]["url"],
            "https://hooks.example.com/start"
        );
        assert!(!config.legacy_extra.contains_key("hooks"));

        assert!(config_set(&config_path, "hooks", r#"[]"#).is_err());
        assert!(config_set(&config_path, "hooks", r#"{"Unknown":[]}"#).is_err());
        assert!(
            config_set(
                &config_path,
                "hooks",
                r#"{"PreToolUse":[{"hooks":[{"type":"command"}]}]}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "hooks",
                r#"{"PreToolUse":[{"hooks":[{"type":"http","url":"not-a-url"}]}]}"#
            )
            .is_err()
        );

        let reset = config_reset(&config_path, "hooks").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("\"hooks\""));

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_release_login_survey_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.force_login_org_uuid = Some("org-123".to_string());
        project.otel_headers_helper = Some("/bin/otel".to_string());
        project.feedback_survey_rate = Some(0.5);
        project.company_announcements = vec!["Deploy freeze".to_string()];
        project.auto_updates_channel = Some("stable".to_string());
        project.disable_deep_link_registration = Some("disable".to_string());
        project.poemai_md_excludes = vec!["**/legacy/POEMAI.md".to_string()];
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "feedbackSurveyRate").unwrap(),
            CommandOutput::Value {
                key: "feedbackSurveyRate".to_string(),
                value: "0.5".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "companyAnnouncements").unwrap(),
            CommandOutput::Value {
                key: "companyAnnouncements".to_string(),
                value: r#"["Deploy freeze"]"#.to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "autoUpdatesChannel").unwrap(),
            CommandOutput::Value {
                key: "autoUpdatesChannel".to_string(),
                value: "stable".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-release-login-survey-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        for (key, value) in [
            ("forceLoginOrgUUID", "org-456"),
            ("otelHeadersHelper", "/bin/otel-helper"),
            ("feedbackSurveyRate", "1"),
            ("companyAnnouncements", r#"["A","B"]"#),
            ("autoUpdatesChannel", "latest"),
            ("disableDeepLinkRegistration", "disable"),
            ("poemaiMdExcludes", r#"["**/a/POEMAI.md"]"#),
        ] {
            assert!(matches!(
                config_set(&config_path, key, value).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.force_login_org_uuid.as_deref(), Some("org-456"));
        assert_eq!(
            config.otel_headers_helper.as_deref(),
            Some("/bin/otel-helper")
        );
        assert_eq!(config.feedback_survey_rate, Some(1.0));
        assert_eq!(config.company_announcements, vec!["A", "B"]);
        assert_eq!(config.auto_updates_channel.as_deref(), Some("latest"));
        assert_eq!(
            config.disable_deep_link_registration.as_deref(),
            Some("disable")
        );
        assert_eq!(config.poemai_md_excludes, vec!["**/a/POEMAI.md"]);

        assert!(config_set(&config_path, "feedbackSurveyRate", "1.5").is_err());
        assert!(config_set(&config_path, "autoUpdatesChannel", "beta").is_err());
        assert!(config_set(&config_path, "disableDeepLinkRegistration", "enable").is_err());

        for key in [
            "forceLoginOrgUUID",
            "otelHeadersHelper",
            "feedbackSurveyRate",
            "companyAnnouncements",
            "autoUpdatesChannel",
            "disableDeepLinkRegistration",
            "poemaiMdExcludes",
        ] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("forceLoginOrgUUID"));
        assert!(!source.contains("feedbackSurveyRate"));
        assert!(!source.contains("autoUpdatesChannel"));
        assert!(!source.contains("poemaiMdExcludes"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_output_advisor_fast_agent_policy_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.output_style = Some("concise".to_string());
        project.proactivity = Some(crate::ProactivityLevel::High);
        project.advisor_model = Some("claude-opus-4-6".to_string());
        project.fast_mode = Some(true);
        project.fast_mode_per_session_opt_in = Some(false);
        project.agent = Some("code-reviewer".to_string());
        project.minimum_version = Some("1.2.3".to_string());
        project.plugin_trust_message = Some("Internal plugins are reviewed.".to_string());
        project.api_key_helper = Some("/opt/poem/api-key-helper".to_string());
        project.aws_credential_export = Some("/opt/poem/aws-creds".to_string());
        project.aws_auth_refresh = Some("aws sso login".to_string());
        project.gcp_auth_refresh = Some("gcloud auth application-default login".to_string());
        project.xaa_idp = Some(XaaIdpConfig {
            issuer: "https://idp.example.com".to_string(),
            client_id: "poem-client".to_string(),
            callback_port: Some(39111),
        });
        let config = ResolvedConfig::new(project, Vec::new());

        for (key, expected) in [
            ("outputStyle", "concise"),
            ("proactivity", "high"),
            ("advisorModel", "claude-opus-4-6"),
            ("fastMode", "true"),
            ("fastModePerSessionOptIn", "false"),
            ("agent", "code-reviewer"),
            ("minimumVersion", "1.2.3"),
            ("pluginTrustMessage", "Internal plugins are reviewed."),
            ("apiKeyHelper", "/opt/poem/api-key-helper"),
            ("awsCredentialExport", "/opt/poem/aws-creds"),
            ("awsAuthRefresh", "aws sso login"),
            ("gcpAuthRefresh", "gcloud auth application-default login"),
            (
                "xaaIdp",
                r#"{"issuer":"https://idp.example.com","clientId":"poem-client","callbackPort":39111}"#,
            ),
        ] {
            assert_eq!(
                config_get(&config, key).unwrap(),
                CommandOutput::Value {
                    key: key.to_string(),
                    value: expected.to_string(),
                }
            );
        }

        let dir = std::env::temp_dir().join(format!(
            "poem-config-output-advisor-fast-agent-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        for (key, value) in [
            ("outputStyle", "verbose"),
            ("proactivity", "medium"),
            ("advisorModel", "claude-sonnet-4-6"),
            ("fastMode", "true"),
            ("fastModePerSessionOptIn", "true"),
            ("agent", "planner"),
            ("minimumVersion", "2.0.0"),
            ("pluginTrustMessage", "Managed trust message"),
            ("apiKeyHelper", "/usr/local/bin/poem-api-key"),
            ("awsCredentialExport", "/usr/local/bin/poem-aws-creds"),
            ("awsAuthRefresh", "aws sso login --profile poem"),
            (
                "gcpAuthRefresh",
                "gcloud auth application-default login --quiet",
            ),
            (
                "xaaIdp",
                r#"{"issuer":"https://idp2.example.com","clientId":"poem-client-2","callbackPort":39112}"#,
            ),
        ] {
            assert!(matches!(
                config_set(&config_path, key, value).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.output_style.as_deref(), Some("verbose"));
        assert_eq!(config.advisor_model.as_deref(), Some("claude-sonnet-4-6"));
        assert_eq!(config.fast_mode, Some(true));
        assert_eq!(config.fast_mode_per_session_opt_in, Some(true));
        assert_eq!(config.agent.as_deref(), Some("planner"));
        assert_eq!(config.minimum_version.as_deref(), Some("2.0.0"));
        assert_eq!(
            config.plugin_trust_message.as_deref(),
            Some("Managed trust message")
        );
        assert_eq!(
            config.api_key_helper.as_deref(),
            Some("/usr/local/bin/poem-api-key")
        );
        assert_eq!(
            config.aws_credential_export.as_deref(),
            Some("/usr/local/bin/poem-aws-creds")
        );
        assert_eq!(
            config.aws_auth_refresh.as_deref(),
            Some("aws sso login --profile poem")
        );
        assert_eq!(
            config.gcp_auth_refresh.as_deref(),
            Some("gcloud auth application-default login --quiet")
        );
        let xaa_idp = config.xaa_idp.as_ref().unwrap();
        assert_eq!(xaa_idp.issuer, "https://idp2.example.com");
        assert_eq!(xaa_idp.client_id, "poem-client-2");
        assert_eq!(xaa_idp.callback_port, Some(39112));

        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(value["outputStyle"], "verbose");
        assert_eq!(value["proactivity"], "medium");
        assert_eq!(value["advisorModel"], "claude-sonnet-4-6");
        assert_eq!(value["fastMode"], true);
        assert_eq!(value["fastModePerSessionOptIn"], true);
        assert_eq!(value["agent"], "planner");
        assert_eq!(value["minimumVersion"], "2.0.0");
        assert_eq!(value["pluginTrustMessage"], "Managed trust message");
        assert_eq!(value["apiKeyHelper"], "/usr/local/bin/poem-api-key");
        assert_eq!(
            value["awsCredentialExport"],
            "/usr/local/bin/poem-aws-creds"
        );
        assert_eq!(value["awsAuthRefresh"], "aws sso login --profile poem");
        assert_eq!(
            value["gcpAuthRefresh"],
            "gcloud auth application-default login --quiet"
        );
        assert_eq!(value["xaaIdp"]["issuer"], "https://idp2.example.com");
        assert_eq!(value["xaaIdp"]["clientId"], "poem-client-2");
        assert_eq!(value["xaaIdp"]["callbackPort"], 39112);

        assert!(config_set(&config_path, "fastMode", "yes").is_err());
        assert!(config_set(&config_path, "fastModePerSessionOptIn", "yes").is_err());
        assert!(
            config_set(
                &config_path,
                "xaaIdp",
                r#"{"issuer":"not-url","clientId":"c"}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "xaaIdp",
                r#"{"issuer":"https://idp.example.com","clientId":"","callbackPort":0}"#
            )
            .is_err()
        );

        for key in [
            "outputStyle",
            "proactivity",
            "advisorModel",
            "fastMode",
            "fastModePerSessionOptIn",
            "agent",
            "minimumVersion",
            "pluginTrustMessage",
            "apiKeyHelper",
            "awsCredentialExport",
            "awsAuthRefresh",
            "gcpAuthRefresh",
            "xaaIdp",
        ] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("outputStyle"));
        assert!(!source.contains("proactivity"));
        assert!(!source.contains("advisorModel"));
        assert!(!source.contains("fastMode"));
        assert!(!source.contains("fastModePerSessionOptIn"));
        assert!(!source.contains("minimumVersion"));
        assert!(!source.contains("pluginTrustMessage"));
        assert!(!source.contains("apiKeyHelper"));
        assert!(!source.contains("awsCredentialExport"));
        assert!(!source.contains("awsAuthRefresh"));
        assert!(!source.contains("gcpAuthRefresh"));
        assert!(!source.contains("xaaIdp"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_remote_default_environment_id_preserves_remote_fields() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.remote_default_environment_id = Some("cloud-1".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "remote.defaultEnvironmentId").unwrap(),
            CommandOutput::Value {
                key: "remote.defaultEnvironmentId".to_string(),
                value: "cloud-1".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-remote-default-environment-id-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{"language":"zh","api":{"format":"auto"},"remote":{"keep":"value","defaultEnvironmentId":"old"}}"#,
        )
        .unwrap();

        assert!(matches!(
            config_set(&config_path, "remote.defaultEnvironmentId", "cloud-2").unwrap(),
            CommandOutput::SetOk { .. }
        ));

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.remote_default_environment_id.as_deref(),
            Some("cloud-2")
        );
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(value["remote"]["defaultEnvironmentId"], "cloud-2");
        assert_eq!(value["remote"]["keep"], "value");

        assert!(matches!(
            config_reset(&config_path, "remote.defaultEnvironmentId").unwrap(),
            CommandOutput::SetOk { .. }
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.remote_default_environment_id, None);
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(
            value["remote"]["defaultEnvironmentId"],
            serde_json::Value::Null
        );
        assert_eq!(value["remote"]["keep"], "value");

        std::fs::write(
            &config_path,
            r#"{"language":"zh","api":{"format":"auto"},"remote":"bad"}"#,
        )
        .unwrap();
        assert!(config_set(&config_path, "remote.defaultEnvironmentId", "cloud-3").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_worktree_settings_preserves_worktree_fields() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.worktree_symlink_directories =
            vec!["node_modules".to_string(), "target".to_string()];
        project.worktree_sparse_paths = vec!["src".to_string(), "docs".to_string()];
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "worktree.symlinkDirectories").unwrap(),
            CommandOutput::Value {
                key: "worktree.symlinkDirectories".to_string(),
                value: r#"["node_modules","target"]"#.to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "worktree.sparsePaths").unwrap(),
            CommandOutput::Value {
                key: "worktree.sparsePaths".to_string(),
                value: r#"["src","docs"]"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-worktree-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{"language":"zh","api":{"format":"auto"},"worktree":{"keep":"value","symlinkDirectories":["old"],"sparsePaths":["old-src"]}}"#,
        )
        .unwrap();

        config_set(
            &config_path,
            "worktree.symlinkDirectories",
            r#"["node_modules","target"]"#,
        )
        .unwrap();
        config_set(&config_path, "worktree.sparsePaths", r#"["src","docs"]"#).unwrap();

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.worktree_symlink_directories,
            vec!["node_modules", "target"]
        );
        assert_eq!(config.worktree_sparse_paths, vec!["src", "docs"]);
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(
            value["worktree"]["symlinkDirectories"],
            serde_json::json!(["node_modules", "target"])
        );
        assert_eq!(
            value["worktree"]["sparsePaths"],
            serde_json::json!(["src", "docs"])
        );
        assert_eq!(value["worktree"]["keep"], "value");

        assert!(config_set(&config_path, "worktree.symlinkDirectories", r#"[""]"#).is_err());
        assert!(config_set(&config_path, "worktree.sparsePaths", r#"[1]"#).is_err());

        for key in ["worktree.symlinkDirectories", "worktree.sparsePaths"] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.worktree_symlink_directories.is_empty());
        assert!(config.worktree_sparse_paths.is_empty());
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(
            value["worktree"]["symlinkDirectories"],
            serde_json::Value::Null
        );
        assert_eq!(value["worktree"]["sparsePaths"], serde_json::Value::Null);
        assert_eq!(value["worktree"]["keep"], "value");

        std::fs::write(
            &config_path,
            r#"{"language":"zh","api":{"format":"auto"},"worktree":"bad"}"#,
        )
        .unwrap();
        assert!(
            config_set(
                &config_path,
                "worktree.symlinkDirectories",
                r#"["node_modules"]"#
            )
            .is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_allow_managed_mcp_servers_only() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.allow_managed_mcp_servers_only = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "allowManagedMcpServersOnly").unwrap(),
            CommandOutput::Value {
                key: "allowManagedMcpServersOnly".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-allow-managed-mcp-servers-only-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "allowManagedMcpServersOnly", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.allow_managed_mcp_servers_only, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""allowManagedMcpServersOnly": true"#));

        let reset = config_reset(&config_path, "allowManagedMcpServersOnly").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.allow_managed_mcp_servers_only, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("allowManagedMcpServersOnly"));

        assert!(config_set(&config_path, "allowManagedMcpServersOnly", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_allow_managed_permission_rules_only() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.allow_managed_permission_rules_only = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "allowManagedPermissionRulesOnly").unwrap(),
            CommandOutput::Value {
                key: "allowManagedPermissionRulesOnly".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-allow-managed-permission-rules-only-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "allowManagedPermissionRulesOnly", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.allow_managed_permission_rules_only, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""allowManagedPermissionRulesOnly": true"#));

        let reset = config_reset(&config_path, "allowManagedPermissionRulesOnly").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.allow_managed_permission_rules_only, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("allowManagedPermissionRulesOnly"));

        assert!(config_set(&config_path, "allowManagedPermissionRulesOnly", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_strict_plugin_only_customization() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.strict_plugin_only_customization =
            Some(StrictPluginOnlyCustomization::Surfaces(vec![
                CustomizationSurface::Skills,
                CustomizationSurface::Hooks,
            ]));
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "strictPluginOnlyCustomization").unwrap(),
            CommandOutput::Value {
                key: "strictPluginOnlyCustomization".to_string(),
                value: r#"["skills","hooks"]"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-strict-plugin-only-customization-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "strictPluginOnlyCustomization", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert!(
            config
                .strict_plugin_only_customization
                .as_ref()
                .unwrap()
                .locks_surface(CustomizationSurface::Agents)
        );
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""strictPluginOnlyCustomization": true"#));

        let result = config_set(
            &config_path,
            "strictPluginOnlyCustomization",
            r#"["skills","mcp"]"#,
        )
        .unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        let policy = config.strict_plugin_only_customization.as_ref().unwrap();
        assert!(policy.locks_surface(CustomizationSurface::Skills));
        assert!(policy.locks_surface(CustomizationSurface::Mcp));
        assert!(!policy.locks_surface(CustomizationSurface::Agents));

        let reset = config_reset(&config_path, "strictPluginOnlyCustomization").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.strict_plugin_only_customization.is_none());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("strictPluginOnlyCustomization"));

        assert!(config_set(&config_path, "strictPluginOnlyCustomization", "skills").is_err());
        assert!(
            config_set(
                &config_path,
                "strictPluginOnlyCustomization",
                r#"["futureSurface"]"#
            )
            .is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_status_line_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.status_line = Some(StatusLineConfig {
            kind: "command".to_string(),
            command: "echo ready".to_string(),
            padding: Some(2),
        });
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "statusLine").unwrap(),
            CommandOutput::Value {
                key: "statusLine".to_string(),
                value: r#"{"type":"command","command":"echo ready","padding":2}"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-status-line-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        let result = config_set(
            &config_path,
            "statusLine",
            r#"{"type":"command","command":"printf status","padding":1}"#,
        )
        .unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        let status_line = config.status_line.as_ref().unwrap();
        assert_eq!(status_line.kind, "command");
        assert_eq!(status_line.command, "printf status");
        assert_eq!(status_line.padding, Some(1));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""statusLine""#));
        assert!(source.contains(r#""command": "printf status""#));

        let reset = config_reset(&config_path, "statusLine").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.status_line.is_none());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("statusLine"));

        assert!(
            config_set(
                &config_path,
                "statusLine",
                r#"{"type":"shell","command":"echo bad"}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "statusLine",
                r#"{"type":"command","command":""}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "statusLine",
                r#"{"type":"command","command":"echo bad","padding":1.5}"#
            )
            .is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_hooks_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.disable_all_hooks = Some(false);
        project.default_shell = Some("bash".to_string());
        project.allow_managed_hooks_only = Some(true);
        project.allowed_http_hook_urls = vec!["https://hooks.example.com/*".to_string()];
        project.http_hook_allowed_env_vars = vec!["TOKEN".to_string()];
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "disableAllHooks").unwrap(),
            CommandOutput::Value {
                key: "disableAllHooks".to_string(),
                value: "false".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "defaultShell").unwrap(),
            CommandOutput::Value {
                key: "defaultShell".to_string(),
                value: "bash".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "allowManagedHooksOnly").unwrap(),
            CommandOutput::Value {
                key: "allowManagedHooksOnly".to_string(),
                value: "true".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "allowedHttpHookUrls").unwrap(),
            CommandOutput::Value {
                key: "allowedHttpHookUrls".to_string(),
                value: r#"["https://hooks.example.com/*"]"#.to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "httpHookAllowedEnvVars").unwrap(),
            CommandOutput::Value {
                key: "httpHookAllowedEnvVars".to_string(),
                value: r#"["TOKEN"]"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-hooks-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        config_set(&config_path, "disableAllHooks", "true").unwrap();
        config_set(&config_path, "defaultShell", "powershell").unwrap();
        config_set(&config_path, "allowManagedHooksOnly", "true").unwrap();
        config_set(
            &config_path,
            "allowedHttpHookUrls",
            r#"["https://hooks.example.com/*","https://audit.example.com/*"]"#,
        )
        .unwrap();
        config_set(
            &config_path,
            "httpHookAllowedEnvVars",
            r#"["TOKEN","AUDIT_TOKEN"]"#,
        )
        .unwrap();

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.disable_all_hooks, Some(true));
        assert_eq!(config.default_shell.as_deref(), Some("powershell"));
        assert_eq!(config.allow_managed_hooks_only, Some(true));
        assert_eq!(config.allowed_http_hook_urls.len(), 2);
        assert_eq!(config.http_hook_allowed_env_vars.len(), 2);

        assert!(config_set(&config_path, "defaultShell", "cmd").is_err());
        assert!(config_set(&config_path, "disableAllHooks", "yes").is_err());
        assert!(config_set(&config_path, "allowedHttpHookUrls", r#"[""]"#).is_err());

        for key in [
            "disableAllHooks",
            "defaultShell",
            "allowManagedHooksOnly",
            "allowedHttpHookUrls",
            "httpHookAllowedEnvVars",
        ] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.disable_all_hooks, None);
        assert_eq!(config.default_shell, None);
        assert_eq!(config.allow_managed_hooks_only, None);
        assert!(config.allowed_http_hook_urls.is_empty());
        assert!(config.http_hook_allowed_env_vars.is_empty());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("disableAllHooks"));
        assert!(!source.contains("defaultShell"));
        assert!(!source.contains("allowManagedHooksOnly"));
        assert!(!source.contains("allowedHttpHookUrls"));
        assert!(!source.contains("httpHookAllowedEnvVars"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_always_thinking_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.always_thinking_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "alwaysThinkingEnabled").unwrap(),
            CommandOutput::Value {
                key: "alwaysThinkingEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-always-thinking-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "alwaysThinkingEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.always_thinking_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""alwaysThinkingEnabled": true"#));

        let reset = config_reset(&config_path, "alwaysThinkingEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.always_thinking_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("alwaysThinkingEnabled"));

        assert!(config_set(&config_path, "alwaysThinkingEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_verbose() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.verbose = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "verbose").unwrap(),
            CommandOutput::Value {
                key: "verbose".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-verbose-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "verbose", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.verbose, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""verbose": true"#));

        let reset = config_reset(&config_path, "verbose").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.verbose, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("verbose"));

        assert!(config_set(&config_path, "verbose", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_preferred_notif_channel() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.preferred_notif_channel = Some("kitty".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "preferredNotifChannel").unwrap(),
            CommandOutput::Value {
                key: "preferredNotifChannel".to_string(),
                value: "kitty".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-preferred-notif-channel-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "preferredNotifChannel", "ghostty").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.preferred_notif_channel.as_deref(), Some("ghostty"));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""preferredNotifChannel": "ghostty""#));

        let reset = config_reset(&config_path, "preferredNotifChannel").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.preferred_notif_channel, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("preferredNotifChannel"));

        assert!(config_set(&config_path, "preferredNotifChannel", "system").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_editor_mode() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.editor_mode = Some("normal".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "editorMode").unwrap(),
            CommandOutput::Value {
                key: "editorMode".to_string(),
                value: "normal".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-editor-mode-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "editorMode", "vim").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.editor_mode.as_deref(), Some("vim"));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""editorMode": "vim""#));

        let reset = config_reset(&config_path, "editorMode").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.editor_mode, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("editorMode"));

        assert!(config_set(&config_path, "editorMode", "emacs").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_teammate_mode() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.teammate_mode = Some("auto".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "teammateMode").unwrap(),
            CommandOutput::Value {
                key: "teammateMode".to_string(),
                value: "auto".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-teammate-mode-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "teammateMode", "in-process").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.teammate_mode.as_deref(), Some("in-process"));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""teammateMode": "in-process""#));

        let reset = config_reset(&config_path, "teammateMode").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.teammate_mode, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("teammateMode"));

        assert!(config_set(&config_path, "teammateMode", "thread").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_theme() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.theme = Some("dark".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "theme").unwrap(),
            CommandOutput::Value {
                key: "theme".to_string(),
                value: "dark".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-theme-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "theme", "light-daltonized").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.theme.as_deref(), Some("light-daltonized"));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""theme": "light-daltonized""#));

        let reset = config_reset(&config_path, "theme").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.theme, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("theme"));

        assert!(config_set(&config_path, "theme", "blue").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_file_suggestion_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.file_suggestion = Some(FileSuggestionConfig {
            kind: "command".to_string(),
            command: "fd --type f".to_string(),
        });
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "fileSuggestion").unwrap(),
            CommandOutput::Value {
                key: "fileSuggestion".to_string(),
                value: r#"{"type":"command","command":"fd --type f"}"#.to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-file-suggestion-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let backup_dir = dir.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir));
        let config_path = dir.join(".poemrc.json");

        let result = config_set(
            &config_path,
            "fileSuggestion",
            r#"{"type":"command","command":"rg --files"}"#,
        )
        .unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        let file_suggestion = config.file_suggestion.as_ref().unwrap();
        assert_eq!(file_suggestion.kind, "command");
        assert_eq!(file_suggestion.command, "rg --files");
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""fileSuggestion""#));
        assert!(source.contains(r#""command": "rg --files""#));

        let reset = config_reset(&config_path, "fileSuggestion").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.file_suggestion.is_none());
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("fileSuggestion"));

        assert!(
            config_set(
                &config_path,
                "fileSuggestion",
                r#"{"type":"shell","command":"echo bad"}"#
            )
            .is_err()
        );
        assert!(
            config_set(
                &config_path,
                "fileSuggestion",
                r#"{"type":"command","command":""}"#
            )
            .is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
        set_test_config_backup_dir(None);
    }

    #[test]
    fn config_get_set_reset_permissions_default_mode_alias() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.permission_mode = "plan".to_string();
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "permissions.defaultMode").unwrap(),
            CommandOutput::Value {
                key: "permissions.defaultMode".to_string(),
                value: "plan".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-permissions-default-mode-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "permissions.defaultMode", "acceptEdits").unwrap();
        assert!(matches!(
            result,
            CommandOutput::SetOk { ref key, ref value }
                if key == "permissions.defaultMode" && value == "acceptEdits"
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.permission_mode, "acceptEdits");
        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["permissions"]["defaultMode"], "acceptEdits");
        assert!(value.get("permissionMode").is_none());

        let reset = config_reset(&config_path, "permissions.defaultMode").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert!(
            value
                .get("permissions")
                .and_then(serde_json::Value::as_object)
                .is_none_or(|permissions| !permissions.contains_key("defaultMode"))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_voice_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.voice_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "voiceEnabled").unwrap(),
            CommandOutput::Value {
                key: "voiceEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-voice-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "voiceEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.voice_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""voiceEnabled": true"#));

        let reset = config_reset(&config_path, "voiceEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.voice_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("voiceEnabled"));

        assert!(config_set(&config_path, "voiceEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_remote_control_at_startup() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.remote_control_at_startup = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "remoteControlAtStartup").unwrap(),
            CommandOutput::Value {
                key: "remoteControlAtStartup".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-remote-control-at-startup-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "remoteControlAtStartup", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.remote_control_at_startup, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""remoteControlAtStartup": true"#));

        let result = config_set(&config_path, "remoteControlAtStartup", "default").unwrap();
        assert!(matches!(
            result,
            CommandOutput::SetOk { ref key, ref value }
                if key == "remoteControlAtStartup" && value == "default"
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.remote_control_at_startup, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("remoteControlAtStartup"));

        let _ = config_set(&config_path, "remoteControlAtStartup", "false").unwrap();
        let reset = config_reset(&config_path, "remoteControlAtStartup").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.remote_control_at_startup, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("remoteControlAtStartup"));

        assert!(config_set(&config_path, "remoteControlAtStartup", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_classifier_permissions_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.classifier_permissions_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "classifierPermissionsEnabled").unwrap(),
            CommandOutput::Value {
                key: "classifierPermissionsEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-classifier-permissions-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "classifierPermissionsEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.classifier_permissions_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""classifierPermissionsEnabled": true"#));

        let reset = config_reset(&config_path, "classifierPermissionsEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.classifier_permissions_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("classifierPermissionsEnabled"));

        assert!(config_set(&config_path, "classifierPermissionsEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_sleep_duration_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.min_sleep_duration_ms = Some(250);
        project.max_sleep_duration_ms = Some(-1);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "minSleepDurationMs").unwrap(),
            CommandOutput::Value {
                key: "minSleepDurationMs".to_string(),
                value: "250".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "maxSleepDurationMs").unwrap(),
            CommandOutput::Value {
                key: "maxSleepDurationMs".to_string(),
                value: "-1".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-sleep-duration-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "minSleepDurationMs", "1000").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let result = config_set(&config_path, "maxSleepDurationMs", "-1").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.min_sleep_duration_ms, Some(1000));
        assert_eq!(config.max_sleep_duration_ms, Some(-1));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""minSleepDurationMs": 1000"#));
        assert!(source.contains(r#""maxSleepDurationMs": -1"#));

        assert!(config_set(&config_path, "minSleepDurationMs", "-1").is_err());
        assert!(config_set(&config_path, "maxSleepDurationMs", "-2").is_err());

        for key in ["minSleepDurationMs", "maxSleepDurationMs"] {
            let reset = config_reset(&config_path, key).unwrap();
            assert!(matches!(reset, CommandOutput::SetOk { .. }));
            let source = std::fs::read_to_string(&config_path).unwrap();
            assert!(!source.contains(key));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_misc_settings_schema_booleans() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.prompt_suggestion_enabled = Some(false);
        project.show_clear_context_on_plan_accept = Some(false);
        project.channels_enabled = Some(false);
        project.prefers_reduced_motion = Some(false);
        project.show_thinking_summaries = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        for key in [
            "promptSuggestionEnabled",
            "showClearContextOnPlanAccept",
            "channelsEnabled",
            "prefersReducedMotion",
            "showThinkingSummaries",
        ] {
            assert_eq!(
                config_get(&config, key).unwrap(),
                CommandOutput::Value {
                    key: key.to_string(),
                    value: "false".to_string(),
                }
            );
        }

        let dir = std::env::temp_dir().join(format!(
            "poem-config-misc-settings-booleans-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        for key in [
            "promptSuggestionEnabled",
            "showClearContextOnPlanAccept",
            "channelsEnabled",
            "prefersReducedMotion",
            "showThinkingSummaries",
        ] {
            let result = config_set(&config_path, key, "true").unwrap();
            assert!(matches!(result, CommandOutput::SetOk { .. }));
            let source = std::fs::read_to_string(&config_path).unwrap();
            assert!(source.contains(&format!(r#""{key}": true"#)));
            assert!(config_set(&config_path, key, "yes").is_err());

            let reset = config_reset(&config_path, key).unwrap();
            assert!(matches!(reset, CommandOutput::SetOk { .. }));
            let source = std::fs::read_to_string(&config_path).unwrap();
            assert!(!source.contains(key));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_kairos_and_channel_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.assistant = Some(false);
        project.assistant_name = Some("Helper".to_string());
        project.allowed_channel_plugins = Some(vec![ChannelPluginAllowlistEntry {
            marketplace: "poemai-tools".to_string(),
            plugin: "channels".to_string(),
        }]);
        project.default_view = Some("chat".to_string());
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "assistant").unwrap(),
            CommandOutput::Value {
                key: "assistant".to_string(),
                value: "false".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "assistantName").unwrap(),
            CommandOutput::Value {
                key: "assistantName".to_string(),
                value: "Helper".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "defaultView").unwrap(),
            CommandOutput::Value {
                key: "defaultView".to_string(),
                value: "chat".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-kairos-channel-settings-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        assert!(matches!(
            config_set(&config_path, "assistant", "true").unwrap(),
            CommandOutput::SetOk { .. }
        ));
        assert!(matches!(
            config_set(&config_path, "assistantName", "Kai").unwrap(),
            CommandOutput::SetOk { .. }
        ));
        assert!(matches!(
            config_set(
                &config_path,
                "allowedChannelPlugins",
                r#"[{"marketplace":"poemai-tools","plugin":"channels"}]"#,
            )
            .unwrap(),
            CommandOutput::SetOk { .. }
        ));
        assert!(matches!(
            config_set(&config_path, "defaultView", "transcript").unwrap(),
            CommandOutput::SetOk { .. }
        ));

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.assistant, Some(true));
        assert_eq!(config.assistant_name.as_deref(), Some("Kai"));
        assert_eq!(config.default_view.as_deref(), Some("transcript"));
        assert_eq!(
            config
                .allowed_channel_plugins
                .as_ref()
                .and_then(|items| items.first())
                .map(|entry| (entry.marketplace.as_str(), entry.plugin.as_str())),
            Some(("poemai-tools", "channels"))
        );
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""assistant": true"#));
        assert!(source.contains(r#""assistantName": "Kai""#));
        assert!(source.contains(r#""allowedChannelPlugins""#));
        assert!(source.contains(r#""defaultView": "transcript""#));

        assert!(config_set(&config_path, "defaultView", "summary").is_err());
        assert!(
            config_set(
                &config_path,
                "allowedChannelPlugins",
                r#"[{"marketplace":""}]"#
            )
            .is_err()
        );

        for key in [
            "assistant",
            "assistantName",
            "allowedChannelPlugins",
            "defaultView",
        ] {
            assert!(matches!(
                config_reset(&config_path, key).unwrap(),
                CommandOutput::SetOk { .. }
            ));
        }
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.assistant, None);
        assert_eq!(config.assistant_name, None);
        assert_eq!(config.allowed_channel_plugins, None);
        assert_eq!(config.default_view, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_push_notification_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.task_complete_notif_enabled = Some(false);
        project.input_needed_notif_enabled = Some(false);
        project.agent_push_notif_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        for key in [
            "taskCompleteNotifEnabled",
            "inputNeededNotifEnabled",
            "agentPushNotifEnabled",
        ] {
            assert_eq!(
                config_get(&config, key).unwrap(),
                CommandOutput::Value {
                    key: key.to_string(),
                    value: "false".to_string(),
                }
            );
        }

        let dir = std::env::temp_dir().join(format!(
            "poem-config-push-notifs-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        for key in [
            "taskCompleteNotifEnabled",
            "inputNeededNotifEnabled",
            "agentPushNotifEnabled",
        ] {
            let result = config_set(&config_path, key, "true").unwrap();
            assert!(matches!(result, CommandOutput::SetOk { .. }));
            let source = std::fs::read_to_string(&config_path).unwrap();
            assert!(source.contains(&format!(r#""{key}": true"#)));
            assert!(config_set(&config_path, key, "yes").is_err());

            let reset = config_reset(&config_path, key).unwrap();
            assert!(matches!(reset, CommandOutput::SetOk { .. }));
            let source = std::fs::read_to_string(&config_path).unwrap();
            assert!(!source.contains(key));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_auto_compact_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.auto_compact_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "autoCompactEnabled").unwrap(),
            CommandOutput::Value {
                key: "autoCompactEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-auto-compact-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "autoCompactEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.auto_compact_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""autoCompactEnabled": true"#));

        let reset = config_reset(&config_path, "autoCompactEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.auto_compact_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("autoCompactEnabled"));

        assert!(config_set(&config_path, "autoCompactEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_file_checkpointing_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.file_checkpointing_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "fileCheckpointingEnabled").unwrap(),
            CommandOutput::Value {
                key: "fileCheckpointingEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-file-checkpointing-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "fileCheckpointingEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.file_checkpointing_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""fileCheckpointingEnabled": true"#));

        let reset = config_reset(&config_path, "fileCheckpointingEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.file_checkpointing_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("fileCheckpointingEnabled"));

        assert!(config_set(&config_path, "fileCheckpointingEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_terminal_progress_bar_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.terminal_progress_bar_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "terminalProgressBarEnabled").unwrap(),
            CommandOutput::Value {
                key: "terminalProgressBarEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-terminal-progress-bar-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "terminalProgressBarEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.terminal_progress_bar_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""terminalProgressBarEnabled": true"#));

        let reset = config_reset(&config_path, "terminalProgressBarEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.terminal_progress_bar_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("terminalProgressBarEnabled"));

        assert!(config_set(&config_path, "terminalProgressBarEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_todo_feature_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.todo_feature_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "todoFeatureEnabled").unwrap(),
            CommandOutput::Value {
                key: "todoFeatureEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-todo-feature-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "todoFeatureEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.todo_feature_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""todoFeatureEnabled": true"#));

        let reset = config_reset(&config_path, "todoFeatureEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.todo_feature_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("todoFeatureEnabled"));

        assert!(config_set(&config_path, "todoFeatureEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_show_turn_duration() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.show_turn_duration = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "showTurnDuration").unwrap(),
            CommandOutput::Value {
                key: "showTurnDuration".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-show-turn-duration-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "showTurnDuration", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.show_turn_duration, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""showTurnDuration": true"#));

        let reset = config_reset(&config_path, "showTurnDuration").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.show_turn_duration, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("showTurnDuration"));

        assert!(config_set(&config_path, "showTurnDuration", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_auto_memory_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.memory.auto_memory_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "autoMemoryEnabled").unwrap(),
            CommandOutput::Value {
                key: "autoMemoryEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-auto-memory-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "autoMemoryEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.memory.auto_memory_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""autoMemoryEnabled": true"#));

        let reset = config_reset(&config_path, "autoMemoryEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.memory.auto_memory_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("autoMemoryEnabled"));

        assert!(config_set(&config_path, "autoMemoryEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_auto_memory_directory() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.memory.auto_memory_directory = Some(PathBuf::from("D:/mem"));
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "autoMemoryDirectory").unwrap(),
            CommandOutput::Value {
                key: "autoMemoryDirectory".to_string(),
                value: "D:/mem".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-auto-memory-directory-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "autoMemoryDirectory", "D:/custom-memory").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.memory.auto_memory_directory,
            Some(PathBuf::from("D:/custom-memory"))
        );
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""autoMemoryDirectory": "D:/custom-memory""#));

        let reset = config_reset(&config_path, "autoMemoryDirectory").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.memory.auto_memory_directory, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("autoMemoryDirectory"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_set_reset_auto_dream_enabled() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.memory.auto_dream_enabled = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "autoDreamEnabled").unwrap(),
            CommandOutput::Value {
                key: "autoDreamEnabled".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-auto-dream-enabled-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "autoDreamEnabled", "true").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.memory.auto_dream_enabled, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""autoDreamEnabled": true"#));

        let reset = config_reset(&config_path, "autoDreamEnabled").unwrap();
        assert!(matches!(reset, CommandOutput::SetOk { .. }));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.memory.auto_dream_enabled, None);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(!source.contains("autoDreamEnabled"));

        assert!(config_set(&config_path, "autoDreamEnabled", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_and_set_plans_directory() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.plans_directory = Some("team-plans".to_string());
        let config = ResolvedConfig::new(project, Vec::new());
        assert_eq!(
            config_get(&config, "plansDirectory").unwrap(),
            CommandOutput::Value {
                key: "plansDirectory".to_string(),
                value: "team-plans".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-plans-directory-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "plansDirectory", "project-plans").unwrap();
        assert!(matches!(
            result,
            CommandOutput::SetOk { ref key, ref value }
                if key == "plansDirectory" && value == "project-plans"
        ));
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.plans_directory.as_deref(), Some("project-plans"));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""plansDirectory": "project-plans""#));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_set_accepts_schema_style_key_aliases_and_writes_camel_case_json() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-schema-aliases-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        assert!(matches!(
            config_set(&config_path, "api.baseUrl", "https://api.example.test").unwrap(),
            CommandOutput::SetOk { ref key, .. } if key == "api.base_url"
        ));
        assert!(matches!(
            config_set(&config_path, "api.maxTokens", "4096").unwrap(),
            CommandOutput::SetOk { ref key, .. } if key == "api.max_tokens"
        ));
        assert!(matches!(
            config_set(&config_path, "permissionMode", "acceptEdits").unwrap(),
            CommandOutput::SetOk { ref key, .. } if key == "permission_mode"
        ));

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.api.base_url.as_deref(),
            Some("https://api.example.test")
        );
        assert_eq!(config.api.max_tokens, Some(4096));
        assert_eq!(config.permission_mode, "acceptEdits");
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""baseUrl": "https://api.example.test""#));
        assert!(source.contains(r#""maxTokens": 4096"#));
        assert!(source.contains(r#""permissionMode": "acceptEdits""#));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_set_preserves_unknown_settings_fields_like_ts_passthrough_updates() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-set-preserve-unknown-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto", "unknownApi": "keep"},
  "permissions": {"allow": ["Read(src/**)"], "futurePermissionKey": true},
  "pluginConfigs": {"custom-plugin": {"enabled": true}},
  "unknownRoot": {"keep": true}
}"#,
        )
        .unwrap();

        config_set(&config_path, "diffTool", "terminal").unwrap();
        config_set(&config_path, "api.baseUrl", "https://api.example.test").unwrap();

        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(value["diffTool"], "terminal");
        assert_eq!(value["api"]["baseUrl"], "https://api.example.test");
        assert_eq!(value["api"]["unknownApi"], "keep");
        assert_eq!(value["permissions"]["allow"][0], "Read(src/**)");
        assert_eq!(value["permissions"]["futurePermissionKey"], true);
        assert_eq!(value["pluginConfigs"]["custom-plugin"]["enabled"], true);
        assert_eq!(value["unknownRoot"]["keep"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_set_preserves_global_auth_state_like_ts_guard() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-set-preserve-auth-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "oauthAccount": {"accountUuid": "acct_123", "emailAddress": "user@example.test"},
  "hasCompletedOnboarding": true,
  "diffTool": "auto"
}"#,
        )
        .unwrap();

        config_set(&config_path, "diffTool", "terminal").unwrap();

        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(value["diffTool"], "terminal");
        assert_eq!(value["oauthAccount"]["accountUuid"], "acct_123");
        assert_eq!(value["hasCompletedOnboarding"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_reset_preserves_global_auth_state_like_ts_guard() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-reset-preserve-auth-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "oauthAccount": {"accountUuid": "acct_123"},
  "hasCompletedOnboarding": true,
  "diffTool": "terminal"
}"#,
        )
        .unwrap();

        config_reset(&config_path, "diffTool").unwrap();

        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(value.get("diffTool"), None);
        assert_eq!(value["oauthAccount"]["accountUuid"], "acct_123");
        assert_eq!(value["hasCompletedOnboarding"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_update_refuses_to_drop_global_auth_state_like_ts_guard() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-refuse-auth-loss-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");
        let original = r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "oauthAccount": {"accountUuid": "acct_123"},
  "hasCompletedOnboarding": true,
  "diffTool": "auto"
}"#;
        std::fs::write(&config_path, original).unwrap();

        let error = update_json_config(&config_path, |root| {
            root.remove("oauthAccount");
            root.remove("hasCompletedOnboarding");
            root.insert(
                "diffTool".to_string(),
                serde_json::Value::String("terminal".to_string()),
            );
            Ok(())
        })
        .unwrap_err();

        assert!(matches!(
            error,
            ConfigError::InvalidField { ref field, ref reason }
                if field == "authState" && reason.contains("oauthAccount")
        ));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(value["diffTool"], "auto");
        assert_eq!(value["oauthAccount"]["accountUuid"], "acct_123");
        assert_eq!(value["hasCompletedOnboarding"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_set_rejects_invalid_diff_tool() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-diff-tool-invalid-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        assert!(config_set(&config_path, "diffTool", "vscode").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_and_set_legacy_ide_settings_booleans() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.auto_connect_ide = Some(true);
        project.auto_install_ide_extension = Some(false);
        project.has_ide_auto_connect_dialog_been_shown = true;
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "autoConnectIde").unwrap(),
            CommandOutput::Value {
                key: "autoConnectIde".to_string(),
                value: "true".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "autoInstallIdeExtension").unwrap(),
            CommandOutput::Value {
                key: "autoInstallIdeExtension".to_string(),
                value: "false".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "hasIdeAutoConnectDialogBeenShown").unwrap(),
            CommandOutput::Value {
                key: "hasIdeAutoConnectDialogBeenShown".to_string(),
                value: "true".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-ide-bools-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        config_set(&config_path, "autoConnectIde", "true").unwrap();
        config_set(&config_path, "autoInstallIdeExtension", "false").unwrap();
        config_set(&config_path, "hasIdeAutoConnectDialogBeenShown", "true").unwrap();

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.auto_connect_ide, Some(true));
        assert_eq!(config.auto_install_ide_extension, Some(false));
        assert!(config.has_ide_auto_connect_dialog_been_shown);
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""autoConnectIde": true"#));
        assert!(source.contains(r#""autoInstallIdeExtension": false"#));
        assert!(source.contains(r#""hasIdeAutoConnectDialogBeenShown": true"#));

        assert!(config_set(&config_path, "autoConnectIde", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_and_set_skip_web_fetch_preflight() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        let unset_config = ResolvedConfig::new(project.clone(), Vec::new());
        assert_eq!(
            config_get(&unset_config, "skipWebFetchPreflight").unwrap(),
            CommandOutput::Value {
                key: "skipWebFetchPreflight".to_string(),
                value: String::new(),
            }
        );

        project.skip_web_fetch_preflight = Some(true);
        let config = ResolvedConfig::new(project, Vec::new());
        assert_eq!(
            config_get(&config, "skipWebFetchPreflight").unwrap(),
            CommandOutput::Value {
                key: "skipWebFetchPreflight".to_string(),
                value: "true".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-web-fetch-preflight-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        config_set(&config_path, "skipWebFetchPreflight", "true").unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.skip_web_fetch_preflight, Some(true));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""skipWebFetchPreflight": true"#));

        config_set(&config_path, "skipWebFetchPreflight", "false").unwrap();
        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.skip_web_fetch_preflight, Some(false));
        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""skipWebFetchPreflight": false"#));

        assert!(config_set(&config_path, "skipWebFetchPreflight", "yes").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_get_and_set_auto_mode_prompt_settings() {
        let mut project = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        project.disable_auto_mode = Some("disable".to_string());
        project.skip_dangerous_mode_permission_prompt = Some(true);
        project.skip_auto_permission_prompt = Some(true);
        project.use_auto_mode_during_plan = Some(false);
        let config = ResolvedConfig::new(project, Vec::new());

        assert_eq!(
            config_get(&config, "disableAutoMode").unwrap(),
            CommandOutput::Value {
                key: "disableAutoMode".to_string(),
                value: "disable".to_string(),
            }
        );
        assert_eq!(
            config_get(&config, "useAutoModeDuringPlan").unwrap(),
            CommandOutput::Value {
                key: "useAutoModeDuringPlan".to_string(),
                value: "false".to_string(),
            }
        );

        let dir = std::env::temp_dir().join(format!(
            "poem-config-auto-mode-prompt-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        config_set(&config_path, "disableAutoMode", "disable").unwrap();
        config_set(&config_path, "skipDangerousModePermissionPrompt", "true").unwrap();
        config_set(&config_path, "skipAutoPermissionPrompt", "true").unwrap();
        config_set(&config_path, "useAutoModeDuringPlan", "false").unwrap();
        config_set(
            &config_path,
            "autoMode",
            r#"{"allow":["Read"],"soft_deny":["Bash(git push:*)"],"deny":["Bash(rm:*)"],"environment":["repo"]}"#,
        )
        .unwrap();

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(config.disable_auto_mode.as_deref(), Some("disable"));
        assert_eq!(config.skip_dangerous_mode_permission_prompt, Some(true));
        assert_eq!(config.skip_auto_permission_prompt, Some(true));
        assert_eq!(config.use_auto_mode_during_plan, Some(false));
        let auto_mode = config.auto_mode.as_ref().unwrap();
        assert_eq!(auto_mode.allow, vec!["Read"]);
        assert_eq!(auto_mode.soft_deny, vec!["Bash(git push:*)"]);
        assert_eq!(auto_mode.deny, vec!["Bash(rm:*)"]);
        assert_eq!(auto_mode.environment, vec!["repo"]);

        assert!(config_set(&config_path, "disableAutoMode", "false").is_err());
        assert!(config_set(&config_path, "skipAutoPermissionPrompt", "yes").is_err());
        assert!(config_set(&config_path, "autoMode", "not-json").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_config_entries_includes_permission_rules() {
        let api = ApiConfig::new("auto").unwrap();
        let mut project = ProjectConfig::new("zh", api).unwrap();
        project
            .permissions
            .allow
            .push("WebFetch(domain:example.com)".to_string());
        project
            .permissions
            .deny
            .push("WebFetch(domain:blocked.example.com)".to_string());
        let config = ResolvedConfig::new(project, Vec::new());
        let entries = collect_config_entries(&config);
        assert_eq!(
            entries.get("permissions.allow").map(String::as_str),
            Some("WebFetch(domain:example.com)")
        );
        assert_eq!(
            entries.get("permissions.deny").map(String::as_str),
            Some("WebFetch(domain:blocked.example.com)")
        );
    }

    #[test]
    fn persist_permission_rule_updates_permissions_without_dropping_unknown_fields() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-permissions-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "permissions": {
    "allow": ["WebFetch(domain:old.example.com)"],
    "deny": ["WebFetch(domain:example.com)"]
  }
}"#,
        )
        .unwrap();

        persist_permission_rule(&config_path, "WebFetch(domain:example.com)", true).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""unknown""#));
        assert!(source.contains(r#""WebFetch(domain:old.example.com)""#));
        assert!(source.contains(r#""WebFetch(domain:example.com)""#));

        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        let allow = value["permissions"]["allow"].as_array().unwrap();
        let deny = value["permissions"]["deny"].as_array().unwrap();
        assert_eq!(allow.len(), 2);
        assert!(deny.is_empty());

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.permissions.allow,
            vec![
                "WebFetch(domain:old.example.com)".to_string(),
                "WebFetch(domain:example.com)".to_string()
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_permission_update_helpers_cover_ask_replace_remove_mode_and_directories() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-permission-update-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "permissions": {
    "allow": ["Bash(npm:*)"],
    "ask": ["Read(secret/**)"],
    "additionalDirectories": ["old-dir"]
  }
}"#,
        )
        .unwrap();

        persist_permission_rule_for_behavior(&config_path, "Read(tmp/**)", "ask").unwrap();
        remove_permission_rule_for_behavior(&config_path, "Read(secret/**)", "ask").unwrap();
        replace_permission_rules_for_behavior(
            &config_path,
            &["PowerShell(Get-Process)".to_string()],
            "allow",
        )
        .unwrap();
        persist_additional_directories(&config_path, &["new-dir".to_string()], true).unwrap();
        persist_additional_directories(&config_path, &["old-dir".to_string()], false).unwrap();
        persist_permission_default_mode(&config_path, "acceptEdits").unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(
            value["permissions"]["allow"],
            serde_json::json!(["PowerShell(Get-Process)"])
        );
        assert_eq!(
            value["permissions"]["ask"],
            serde_json::json!(["Read(tmp/**)"])
        );
        assert_eq!(
            value["permissions"]["additionalDirectories"],
            serde_json::json!(["new-dir"])
        );
        assert_eq!(value["permissions"]["defaultMode"], "acceptEdits");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_permission_update_writes_atomically_without_temp_leftover() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-permission-atomic-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        persist_permission_rule_for_behavior(&config_path, "Read(src/**)", "allow").unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""Read(src/**)""#));
        let leftovers = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                let name = entry.file_name().to_string_lossy().to_string();
                name.starts_with("..poemrc.json.")
            })
            .count();
        assert_eq!(leftovers, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_update_uses_os_lock_and_refuses_concurrent_write() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-lockfile-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");
        std::fs::write(
            &config_path,
            r#"{"language":"zh","api":{"format":"auto"},"diffTool":"auto"}"#,
        )
        .unwrap();
        let lock_path = dir.join("settings.json.lock");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        held.lock().unwrap();

        let error = config_set(&config_path, "diffTool", "terminal").unwrap_err();
        assert!(matches!(
            error,
            ConfigError::Io { path, reason }
                if path == lock_path && reason.contains("配置文件锁已存在")
        ));
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(
            value.get("diffTool").and_then(serde_json::Value::as_str),
            Some("auto")
        );

        drop(held);
        config_set(&config_path, "diffTool", "terminal").unwrap();
        assert!(lock_path.exists());
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(
            value.get("diffTool").and_then(serde_json::Value::as_str),
            Some("terminal")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_config_mutation_preserves_unknown_and_auth_state() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-shared-mutation-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        set_test_config_backup_dir(Some(dir.join("backups")));
        let config_path = dir.join("settings.json");
        std::fs::write(
            &config_path,
            serde_json::to_vec_pretty(&serde_json::json!({
                "api": { "format": "auto" },
                "oauthAccount": { "accountId": "account-1" },
                "hasCompletedOnboarding": true,
                "unknown": { "keep": [1, 2, 3] }
            }))
            .unwrap(),
        )
        .unwrap();

        mutate_json_config_atomic(&config_path, |root| {
            root.insert("language".to_string(), serde_json::json!("zh-CN"));
            Ok(())
        })
        .unwrap();

        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&config_path).unwrap()).unwrap();
        assert_eq!(value["language"], "zh-CN");
        assert_eq!(value["api"]["format"], "auto");
        assert_eq!(value["oauthAccount"]["accountId"], "account-1");
        assert_eq!(value["hasCompletedOnboarding"], true);
        assert_eq!(value["unknown"]["keep"], serde_json::json!([1, 2, 3]));
        assert!(dir.join("settings.json.lock").exists());

        set_test_config_backup_dir(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_update_reuses_unheld_lock_inode_without_deleting_it() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-stale-lockfile-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");
        std::fs::write(
            &config_path,
            r#"{"language":"zh","api":{"format":"auto"},"diffTool":"auto"}"#,
        )
        .unwrap();
        let lock_path = dir.join("settings.json.lock");
        std::fs::write(&lock_path, "pid=crashed").unwrap();

        config_set(&config_path, "diffTool", "terminal").unwrap();

        assert!(lock_path.exists());
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(
            value.get("diffTool").and_then(serde_json::Value::as_str),
            Some("terminal")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_update_creates_timestamped_backup_and_rotates_like_ts() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-backup-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_home = dir.join("config-home");
        let backup_dir = config_home.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        set_test_config_backup_dir(Some(backup_dir.clone()));

        let config_path = dir.join("settings.json");
        std::fs::write(
            &config_path,
            r#"{"language":"zh","api":{"format":"auto"},"diffTool":"auto"}"#,
        )
        .unwrap();
        for stamp in [10_u64, 20, 30, 40, 50, 60] {
            std::fs::write(
                backup_dir.join(format!("settings.json.backup.{stamp}")),
                format!("old-{stamp}"),
            )
            .unwrap();
        }

        config_set(&config_path, "diffTool", "terminal").unwrap();

        let mut backups = std::fs::read_dir(&backup_dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.starts_with("settings.json.backup."))
            .collect::<Vec<_>>();
        backups.sort();
        assert_eq!(backups.len(), 5);
        assert!(backups.iter().any(|name| {
            std::fs::read_to_string(backup_dir.join(name))
                .unwrap()
                .contains(r#""diffTool":"auto""#)
        }));
        assert!(
            !backups
                .iter()
                .any(|name| name.ends_with(".10") || name.ends_with(".20"))
        );

        set_test_config_backup_dir(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permission_rule_removal_normalizes_legacy_tool_names_like_ts() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-permission-legacy-remove-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "permissions": {
    "allow": ["KillShell", "Bash(echo \\(ok\\))"],
    "deny": ["KillShell"]
  }
}"#,
        )
        .unwrap();

        remove_permission_rule_for_behavior(&config_path, "TaskStop", "allow").unwrap();
        persist_permission_rule_for_behavior(&config_path, "TaskStop", "allow").unwrap();
        remove_permission_rule_for_behavior(&config_path, "Bash(echo \\(ok\\))", "allow").unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(
            value["permissions"]["allow"],
            serde_json::json!(["TaskStop"])
        );
        assert_eq!(
            value["permissions"]["deny"],
            serde_json::json!(["KillShell"])
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn add_rules_persistence_keeps_opposite_behavior_and_normalizes_duplicates_like_ts() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-permission-add-rules-ts-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "permissions": {
    "allow": ["Bash(*)", "KillShell"],
    "deny": ["Bash", "TaskStop"]
  }
}"#,
        )
        .unwrap();

        persist_permission_rule_for_behavior(&config_path, "Bash", "allow").unwrap();
        persist_permission_rule_for_behavior(&config_path, "TaskStop", "allow").unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(
            value["permissions"]["allow"],
            serde_json::json!(["Bash(*)", "KillShell"])
        );
        assert_eq!(
            value["permissions"]["deny"],
            serde_json::json!(["Bash", "TaskStop"])
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_bool_field_preserves_unknown_fields() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-bool-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true}
}"#,
        )
        .unwrap();

        persist_legacy_bool_field(&config_path, "hasAcknowledgedCostThreshold", true).unwrap();
        persist_legacy_bool_field(&config_path, "voiceEnabled", false).unwrap();
        persist_legacy_bool_field(&config_path, "hasVisitedExtraUsage", true).unwrap();
        persist_legacy_bool_field(&config_path, "poemInChromeDefaultEnabled", true).unwrap();
        persist_legacy_bool_field(&config_path, "fastMode", true).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        assert!(source.contains(r#""unknown""#));
        assert!(source.contains(r#""hasAcknowledgedCostThreshold": true"#));
        assert!(source.contains(r#""voiceEnabled": false"#));
        assert!(source.contains(r#""hasVisitedExtraUsage": true"#));
        assert!(source.contains(r#""poemInChromeDefaultEnabled": true"#));
        assert!(source.contains(r#""fastMode": true"#));

        let config = read_project_config_file(&config_path).unwrap();
        assert!(config.has_acknowledged_cost_threshold);
        assert!(!config.idle_return_dismissed);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_reset_removes_fast_mode_like_ts_undefined_update() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-reset-fast-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");
        std::fs::write(&config_path, r#"{"fastMode":true,"unknown":true}"#).unwrap();

        let output = config_reset(&config_path, "fastMode").unwrap();

        assert_eq!(
            output,
            CommandOutput::SetOk {
                key: "fastMode".to_string(),
                value: "<removed>".to_string()
            }
        );
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(value.get("fastMode"), None);
        assert_eq!(value["unknown"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_companion_helpers_preserve_unknown_and_drop_stale_bones() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-companion-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "companion": {
    "name": "Old",
    "personality": "steady",
    "hatched_at": 7,
    "bones": {"rarity": "legendary"}
  },
  "companionMuted": true
}"#,
        )
        .unwrap();

        let restored = read_legacy_companion_field(&config_path).unwrap().unwrap();
        assert_eq!(restored, LegacyCompanionConfig::new("Old", "steady", 7));
        assert_eq!(
            read_legacy_companion_muted_field(&config_path).unwrap(),
            Some(true)
        );

        persist_legacy_companion_with_muted_fields(
            &config_path,
            &LegacyCompanionConfig::new("Mochi", "curious", 123),
            false,
        )
        .unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(value["companion"]["name"], "Mochi");
        assert_eq!(value["companion"]["personality"], "curious");
        assert_eq!(value["companion"]["hatchedAt"], 123);
        assert!(value["companion"]["bones"].is_null());
        assert_eq!(value["companionMuted"], false);

        remove_legacy_companion_field(&config_path).unwrap();
        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert!(value.get("companion").is_none());
        assert_eq!(value["companionMuted"], false);
        assert_eq!(value["unknown"]["keep"], true);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_bool_object_entry_preserves_unknown_fields_and_entries() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-bool-object-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "hasIdeOnboardingBeenShown": {"old-terminal": true}
}"#,
        )
        .unwrap();

        persist_legacy_bool_object_entry(
            &config_path,
            "hasIdeOnboardingBeenShown",
            "Windows Terminal",
            true,
        )
        .unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(value["hasIdeOnboardingBeenShown"]["old-terminal"], true);
        assert_eq!(value["hasIdeOnboardingBeenShown"]["Windows Terminal"], true);

        let config = read_project_config_file(&config_path).unwrap();
        assert_eq!(
            config.has_ide_onboarding_been_shown.get("Windows Terminal"),
            Some(&true)
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_u32_field_preserves_unknown_fields() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-u32-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "ideHintShownCount": 1
}"#,
        )
        .unwrap();

        persist_legacy_u32_field(&config_path, "ideHintShownCount", 2).unwrap();
        persist_legacy_u32_field(&config_path, "slackAppInstallCount", 3).unwrap();
        persist_legacy_u32_field(&config_path, "btwUseCount", 4).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(value["ideHintShownCount"], 2);
        assert_eq!(value["slackAppInstallCount"], 3);
        assert_eq!(value["btwUseCount"], 4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_passes_visit_preserves_unknown_and_keeps_remaining_when_cache_missing() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-passes-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "passesLastSeenRemaining": 7
}"#,
        )
        .unwrap();

        persist_legacy_passes_visit(&config_path, None).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(value["hasVisitedPasses"], true);
        assert_eq!(value["passesLastSeenRemaining"], 7);

        persist_legacy_passes_visit(&config_path, Some(3)).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(value["hasVisitedPasses"], true);
        assert_eq!(value["passesLastSeenRemaining"], 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_string_field_persists_editor_mode_only() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-string-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "editorMode": "normal"
}"#,
        )
        .unwrap();

        persist_legacy_string_field(&config_path, "editorMode", "vim").unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(value["editorMode"], "vim");
        assert!(persist_legacy_string_field(&config_path, "theme", "dark").is_err());
        assert!(persist_legacy_string_field(&config_path, "editorMode", "emacs").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_theme_field_accepts_ts_picker_values_and_preserves_unknown() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-theme-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "theme": "dark"
}"#,
        )
        .unwrap();

        for theme in [
            "auto",
            "dark",
            "light",
            "dark-daltonized",
            "light-daltonized",
            "dark-ansi",
            "light-ansi",
        ] {
            let output = persist_legacy_theme_field(&config_path, theme).unwrap();
            assert!(matches!(output, CommandOutput::SetOk { .. }));
            let source = std::fs::read_to_string(&config_path).unwrap();
            let value: serde_json::Value = serde_json::from_str(&source).unwrap();
            assert_eq!(value["theme"], theme);
            assert_eq!(value["unknown"]["keep"], true);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_theme_field_rejects_unknown_theme() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-theme-invalid-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");

        assert!(persist_legacy_theme_field(&config_path, "blue").is_err());
        assert!(!config_path.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_remote_default_environment_id_preserves_nested_fields() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-remote-env-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.local.json");
        std::fs::write(
            &config_path,
            r#"{"unknown":true,"remote":{"keep":"value","defaultEnvironmentId":"old"}}"#,
        )
        .unwrap();

        persist_legacy_remote_default_environment_id(&config_path, "env-new").unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"], true);
        assert_eq!(value["remote"]["keep"], "value");
        assert_eq!(value["remote"]["defaultEnvironmentId"], "env-new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_remote_default_environment_id_rejects_non_object_remote() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-remote-env-invalid-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.local.json");
        std::fs::write(&config_path, r#"{"remote":false}"#).unwrap();

        let error =
            persist_legacy_remote_default_environment_id(&config_path, "env-new").unwrap_err();
        assert!(error.to_string().contains("remote"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_effort_level_preserves_unknown_and_removes_for_auto() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-effort-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "effortLevel": "low"
}"#,
        )
        .unwrap();

        persist_legacy_effort_level(&config_path, Some("high")).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(value["effortLevel"], "high");

        persist_legacy_effort_level(&config_path, None).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert!(value.get("effortLevel").is_none());
        assert!(persist_legacy_effort_level(&config_path, Some("extreme")).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn persist_legacy_advisor_model_preserves_unknown_and_removes_for_unset() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-legacy-advisor-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{
  "language": "zh",
  "api": {"format": "auto"},
  "unknown": {"keep": true},
  "advisorModel": "claude-opus-4-6"
}"#,
        )
        .unwrap();

        persist_legacy_advisor_model(&config_path, Some("claude-sonnet-4-6")).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert_eq!(value["advisorModel"], "claude-sonnet-4-6");

        persist_legacy_advisor_model(&config_path, None).unwrap();

        let source = std::fs::read_to_string(&config_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&source).unwrap();
        assert_eq!(value["unknown"]["keep"], true);
        assert!(value.get("advisorModel").is_none());
        assert!(persist_legacy_advisor_model(&config_path, Some("")).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_set_creates_file() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-cmd-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        let result = config_set(&config_path, "language", "en").unwrap();
        assert!(matches!(result, CommandOutput::SetOk { .. }));
        assert!(config_path.is_file());

        // cleanup
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_set_accepts_minimal_partial_settings_overlay() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-partial-set-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("settings.json");
        std::fs::write(&config_path, "{}").unwrap();

        config_set(&config_path, "enabledPlugins", r#"{"demo-plugin":true}"#).unwrap();

        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert_eq!(value["enabledPlugins"]["demo-plugin"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn config_set_unknown_key_fails() {
        let dir = std::env::temp_dir().join(format!(
            "poem-config-cmd-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join(".poemrc.json");

        assert!(config_set(&config_path, "unknown.key", "value").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod memory_mode_tests {
    use super::*;
    #[test]
    fn reader_factory_config_roundtrip_preserves_raw_values_and_invalid_write_is_atomic() {
        let root =
            std::env::temp_dir().join(format!("poem-reader-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        let raw = serde_json::json!({"backend":"simple_struct","config":{"llm":{"backend":"ollama","config":{"model_name_or_path":"reader"}},"embedder":{"backend":"sentence_transformer","config":{"model_name_or_path":"embed"}},"chunker":{"backend":"markdown","config":{}},"created_at":"2024-01-01T00:00:00Z"}});
        config_set(&path, "memoryReader", &raw.to_string()).unwrap();
        assert_eq!(
            read_project_config_file(&path).unwrap().legacy_extra["memoryReader"],
            raw
        );
        let before = std::fs::read(&path).unwrap();
        assert!(
            config_set(
                &path,
                "memoryReader",
                r#"{"backend":"invalid","config":{}}"#
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
        config_set(&path, "memoryReader", "null").unwrap();
        assert!(
            read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .get("memoryReader")
                .is_none_or(|value| value.is_null())
        );
        config_reset(&path, "memoryReader").unwrap();
        assert!(
            !read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .contains_key("memoryReader")
        );
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn selected_mode_survives_config_roundtrip_and_rejects_unknown_values() {
        let root = std::env::temp_dir().join(format!("poem-memos-config-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        config_set(
            &path,
            "memoryVector",
            r#"{"endpoint":"https://example.test","collection":"memory","dimensions":2}"#,
        )
        .unwrap();
        assert_eq!(
            read_project_config_file(&path).unwrap().legacy_extra["memoryVector"]["dimensions"],
            2
        );
        assert!(
            config_set(
                &path,
                "memoryVector",
                r#"{"endpoint":"https://example.test","collection":"memory","dimensions":0}"#
            )
            .is_err()
        );
        config_reset(&path, "memoryVector").unwrap();
        assert!(
            !read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .contains_key("memoryVector")
        );
        config_set(
            &path,
            "memoryEmbedding",
            r#"{"model":"embed","dimensions":2}"#,
        )
        .unwrap();
        assert_eq!(
            read_project_config_file(&path).unwrap().legacy_extra["memoryEmbedding"]["model"],
            "embed"
        );
        assert!(
            config_set(
                &path,
                "memoryEmbedding",
                r#"{"model":"embed","dimensions":0}"#
            )
            .is_err()
        );
        config_reset(&path, "memoryEmbedding").unwrap();
        assert!(
            !read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .contains_key("memoryEmbedding")
        );
        config_set(&path, "memoryMode", "memos").unwrap();
        config_set(&path, "memoryPreferenceDedup", "true").unwrap();
        assert_eq!(
            read_project_config_file(&path).unwrap().legacy_extra["memoryPreferenceDedup"],
            true
        );
        assert!(config_set(&path, "memoryPreferenceDedup", "yes").is_err());
        config_reset(&path, "memoryPreferenceDedup").unwrap();
        assert!(
            !read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .contains_key("memoryPreferenceDedup")
        );
        let project = read_project_config_file(&path).unwrap();
        assert_eq!(project.legacy_extra["memoryMode"], "memos");
        assert!(config_set(&path, "memoryMode", "pretend").is_err());
        assert_eq!(
            read_project_config_file(&path).unwrap().legacy_extra["memoryMode"],
            "memos"
        );
        config_reset(&path, "memoryMode").unwrap();
        assert!(
            !read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .contains_key("memoryMode")
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
#[cfg(test)]
mod source_preference_setting_tests {
    use super::*;
    #[test]
    fn shared_source_preference_setting_roundtrips_and_resets() {
        let root =
            std::env::temp_dir().join(format!("poem-source-preferences-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("settings.json");
        std::fs::write(&path, "{}").unwrap();
        config_set(&path, "memorySourcePreferences", "true").unwrap();
        assert_eq!(
            read_project_config_file(&path).unwrap().legacy_extra["memorySourcePreferences"],
            true
        );
        let before = std::fs::read(&path).unwrap();
        assert!(config_set(&path, "memorySourcePreferences", "wrong").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        config_reset(&path, "memorySourcePreferences").unwrap();
        assert!(
            !read_project_config_file(&path)
                .unwrap()
                .legacy_extra
                .contains_key("memorySourcePreferences")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
}
