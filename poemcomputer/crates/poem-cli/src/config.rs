//! 配置命令：list / get / set / reset，经 `poem-config` 持久化。

use crate::settings_path::{
    map_config_error, reload_context_after_settings_commit, writable_config_file_for_set,
};
use crate::{CliContext, CliError};
use poem_config::commands::{
    CommandOutput, collect_config_entries, config_get, config_reset, config_set,
};
use poem_config::{ResolvedSettingSourceKind, SettingSource};
use poem_i18n::{t, t_with_params};
use std::collections::BTreeMap;

/// 配置验证规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigValidationRule {
    /// 配置键。
    pub key: String,
    /// 是否必填。
    pub required: bool,
    /// 允许的值列表（空表示不限制）。
    pub allowed_values: Vec<String>,
    /// 验证说明。
    pub description: String,
}

/// 配置变更记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigChange {
    /// 配置键。
    pub key: String,
    /// 旧值。
    pub old_value: Option<String>,
    /// 新值。
    pub new_value: String,
    /// 变更时间戳。
    pub timestamp: String,
}

fn format_command_output(output: CommandOutput) -> Result<String, CliError> {
    match output {
        CommandOutput::Value { key, value } => Ok(format!("{key}={value}")),
        CommandOutput::SetOk { key, value } => Ok(format!(
            "config: set ok\nkey={key}\nvalue={value}\nconfig_persisted=true"
        )),
        CommandOutput::ValidateOk { message } => Ok(message),
        CommandOutput::ValidateFail { errors } => Err(CliError::Config {
            reason: errors.join("\n"),
        }),
        CommandOutput::Schema { json } => Ok(json),
    }
}

/// 列出合并后的运行配置（脱敏）。
pub fn render_config_list(context: &CliContext) -> Result<String, CliError> {
    let entries = collect_config_entries(&context.runtime_config);
    let mut lines = vec![
        "config: list".to_string(),
        "legacy_type=local-jsx".to_string(),
        "legacy_alias=settings".to_string(),
        "settings_ui=not-rendered".to_string(),
        "settings_tabs=Status,Config,Usage".to_string(),
        format!("entries={}", entries.len()),
        format!("loaded_files={}", context.runtime_config.loaded_files.len()),
        format!(
            "setting_sources={}",
            context.runtime_config.settings_sources.len()
        ),
        format!(
            "setting_source_filter={}",
            render_setting_source_filter(context.runtime_config.setting_source_filter.as_deref())
        ),
    ];
    if context.runtime_config.loaded_files.is_empty() {
        lines.push("loaded_file: <none>".to_string());
    } else {
        for path in &context.runtime_config.loaded_files {
            lines.push(format!("loaded_file: {}", path.display()));
        }
    }
    if context.runtime_config.settings_sources.is_empty() {
        lines.push("setting_source: <none>".to_string());
    } else {
        for source in &context.runtime_config.settings_sources {
            lines.push(format!(
                "setting_source: {}\tpath={}\ttrusted_for_auto_mode={}",
                render_resolved_setting_source(source.source),
                source
                    .path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "<inline-or-managed>".to_string()),
                source.source.is_trusted_for_auto_mode()
            ));
        }
    }
    for (key, value) in &entries {
        if value.is_empty() {
            continue;
        }
        lines.push(format!("  {key}={value}"));
    }
    Ok(lines.join("\n"))
}

fn render_setting_source_filter(filter: Option<&[SettingSource]>) -> String {
    let Some(filter) = filter else {
        return "all-editable".to_string();
    };
    if filter.is_empty() {
        return "<none-editable>".to_string();
    }
    filter
        .iter()
        .map(|source| match source {
            SettingSource::User => "user",
            SettingSource::Project => "project",
            SettingSource::Local => "local",
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn render_resolved_setting_source(source: ResolvedSettingSourceKind) -> &'static str {
    source.as_str()
}

/// 读取单个配置键（脱敏）。
pub fn render_config_get(context: &CliContext, key: &str) -> Result<String, CliError> {
    if key.trim().is_empty() {
        return Err(CliError::Config {
            reason: t("cli.configKeyCannotBeEmpty").to_string(),
        });
    }
    let output = config_get(&context.runtime_config, key).map_err(map_config_error)?;
    format_command_output(output)
}

/// 写入配置并持久化到指定 source 的配置文件。
///
/// 对齐 TS `Config.tsx` 中的 source picker：支持 user / project / local 三种 source。
pub fn set_config_with_source(
    context: &mut CliContext,
    key: String,
    value: String,
    source: Option<&str>,
) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if key.trim().is_empty() {
        return Err(CliError::Config {
            reason: t("cli.configKeyCannotBeEmpty").to_string(),
        });
    }

    let config_path = get_config_path_for_source(context, source)?;

    let output = config_set(&config_path, &key, &value).map_err(map_config_error)?;
    let refresh = reload_context_after_settings_commit(context);
    let mut message = format_command_output(output)?;
    if let Err(error) = refresh {
        message.push_str(&format!(
            "\nWarning: settings committed, runtime reload failed: {error}"
        ));
    }
    message.push_str(&format!("\nconfig_path={}", config_path.display()));
    message.push_str(&format!("\nsettings_source={}", source.unwrap_or("auto")));
    Ok(message)
}

/// 从指定 source 的配置文件删除键。
pub fn reset_config_with_source(
    context: &mut CliContext,
    key: &str,
    source: Option<&str>,
) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    if key.trim().is_empty() {
        return Err(CliError::Config {
            reason: t("cli.configKeyCannotBeEmpty").to_string(),
        });
    }

    let config_path = get_config_path_for_source(context, source)?;

    let output = config_reset(&config_path, key).map_err(map_config_error)?;
    let refresh = reload_context_after_settings_commit(context);
    let mut message = format_command_output(output)?;
    if let Err(error) = refresh {
        message.push_str(&format!(
            "\nWarning: settings committed, runtime reload failed: {error}"
        ));
    }
    message.push_str(&format!("\nconfig_path={}", config_path.display()));
    message.push_str(&format!("\nsettings_source={}", source.unwrap_or("auto")));
    Ok(message)
}

/// 保留旧函数兼容性。
pub fn set_config(
    context: &mut CliContext,
    key: String,
    value: String,
) -> Result<String, CliError> {
    set_config_with_source(context, key, value, None)
}

/// 保留旧函数兼容性。
pub fn reset_config(context: &mut CliContext, key: &str) -> Result<String, CliError> {
    reset_config_with_source(context, key, None)
}

/// 获取指定 source 的配置文件路径。
pub(crate) fn get_config_path_for_source(
    context: &CliContext,
    source: Option<&str>,
) -> Result<std::path::PathBuf, CliError> {
    let requested = match source {
        Some("user") => Some(SettingSource::User),
        Some("project") => Some(SettingSource::Project),
        Some("local") => Some(SettingSource::Local),
        _ => None,
    };
    if requested.is_some_and(|source| {
        !SettingSource::is_allowed(
            context.runtime_config.setting_source_filter.as_deref(),
            source,
        )
    }) {
        return Err(CliError::Config {
            reason: t("cli.config.sourceDisabled"),
        });
    }
    match source {
        Some("user") => writable_user_settings_path(context),
        Some("project") => writable_project_settings_path(context),
        Some("local") => writable_local_settings_path(context),
        None => writable_config_file_for_set(context),
        Some(other) => {
            return Err(CliError::Config {
                reason: t_with_params("cli.unsupportedConfigSource", &[("source", other)]),
            });
        }
    }
    .ok_or_else(|| CliError::Config {
        reason: t("config.writablePathRequired"),
    })
}

/// 获取 user settings 路径。
fn writable_user_settings_path(context: &CliContext) -> Option<std::path::PathBuf> {
    context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
        .and_then(|source| source.path.clone())
        .or_else(|| Some(poem_config::loader::user_settings_file_path()))
}

/// 获取 project settings 路径。
fn writable_project_settings_path(context: &CliContext) -> Option<std::path::PathBuf> {
    poem_config::discover_project_config(&context.workspace_root).or_else(|| {
        Some(poem_config::loader::project_settings_file_path(
            &context.workspace_root,
        ))
    })
}

/// Resolve only the canonical editable local layer, never auxiliary files.
fn writable_local_settings_path(context: &CliContext) -> Option<std::path::PathBuf> {
    Some(poem_config::loader::editable_local_settings_path(
        &context.workspace_root,
    ))
}

/// 验证配置。
pub fn validate_config(
    config: &BTreeMap<String, String>,
    rules: &[ConfigValidationRule],
) -> Vec<String> {
    let mut errors = Vec::new();
    for rule in rules {
        match config.get(&rule.key) {
            Some(value) => {
                if !rule.allowed_values.is_empty() && !rule.allowed_values.contains(value) {
                    errors.push(t_with_params(
                        "config.valueNotInAllowedRange",
                        &[
                            ("key", &rule.key),
                            ("value", value),
                            ("allowed", &format!("{:?}", rule.allowed_values)),
                        ],
                    ));
                }
            }
            None if rule.required => {
                errors.push(t_with_params(
                    "config.missingRequired",
                    &[("key", &rule.key), ("description", &rule.description)],
                ));
            }
            _ => {}
        }
    }
    errors
}

/// 导出配置为环境变量格式。
pub fn export_config_as_env(config: &BTreeMap<String, String>) -> String {
    if config.is_empty() {
        return String::new();
    }
    config
        .iter()
        .map(|(key, value)| {
            let env_key = format!("POEMAI_{}", key.to_uppercase().replace('-', "_"));
            format!("export {}=\"{}\"", env_key, value)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 合并配置。
pub fn merge_config(
    base: &BTreeMap<String, String>,
    overlay: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut merged = base.clone();
    for (key, value) in overlay {
        merged.insert(key.clone(), value.clone());
    }
    merged
}

/// 获取默认验证规则。
pub fn default_validation_rules() -> Vec<ConfigValidationRule> {
    vec![
        ConfigValidationRule {
            key: "model".to_string(),
            required: false,
            allowed_values: Vec::new(),
            description: t("config.descModel"),
        },
        ConfigValidationRule {
            key: "theme".to_string(),
            required: false,
            allowed_values: vec!["dark".to_string(), "light".to_string(), "auto".to_string()],
            description: t("config.descTheme"),
        },
        ConfigValidationRule {
            key: "permissionMode".to_string(),
            required: false,
            allowed_values: vec!["ask".to_string(), "allow".to_string(), "deny".to_string()],
            description: t("config.descPermissionMode"),
        },
        ConfigValidationRule {
            key: "language".to_string(),
            required: false,
            allowed_values: vec!["zh".to_string(), "en".to_string()],
            description: t("config.descLanguage"),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::{
        ApiConfig, ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind,
        ResolvedSettingsSource, SettingSource,
    };
    use std::path::PathBuf;

    #[test]
    fn config_list_from_runtime_config() {
        let api = ApiConfig::new("auto").unwrap();
        let mut project = ProjectConfig::new("zh", api).unwrap();
        project.diff_tool = "terminal".to_string();
        let mut context = CliContext::snapshot();
        context.runtime_config = ResolvedConfig::new(project, Vec::new());
        let output = render_config_list(&context).unwrap();
        assert!(output.contains("config: list"));
        assert!(output.contains("legacy_type=local-jsx"));
        assert!(output.contains("legacy_alias=settings"));
        assert!(output.contains("settings_ui=not-rendered"));
        assert!(output.contains("settings_tabs=Status,Config,Usage"));
        assert!(output.contains("language=zh"));
        assert!(output.contains("diffTool=terminal"));
        assert!(output.contains("setting_source_filter=all-editable"));
    }

    #[test]
    fn config_list_reports_settings_sources_like_ts_settings_layers() {
        let user_path = PathBuf::from("C:/Users/example/.poem/settings.json");
        let project_path = PathBuf::from("D:/work/.poem/settings.json");
        let flag_path = PathBuf::from("D:/work/flag-settings.json");
        let mut context = CliContext::snapshot();
        let project = ProjectConfig::default();
        context.runtime_config = ResolvedConfig::new_with_sources_and_filter(
            project.clone(),
            vec![project_path.clone(), flag_path.clone()],
            vec![
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::UserSettings,
                    project.clone(),
                    Some(user_path.clone()),
                ),
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::ProjectSettings,
                    project.clone(),
                    Some(project_path.clone()),
                ),
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::FlagSettings,
                    project.clone(),
                    Some(flag_path.clone()),
                ),
                ResolvedSettingsSource::new(
                    ResolvedSettingSourceKind::PolicySettings,
                    project,
                    None,
                ),
            ],
            Some(vec![SettingSource::Project]),
        );

        let output = render_config_list(&context).unwrap();

        assert!(output.contains("loaded_files=2"));
        assert!(output.contains("setting_sources=4"));
        assert!(output.contains("setting_source_filter=project"));
        assert!(output.contains("setting_source: userSettings"));
        assert!(output.contains("setting_source: projectSettings"));
        assert!(output.contains("setting_source: flagSettings"));
        assert!(output.contains("setting_source: policySettings"));
        assert!(output.contains("trusted_for_auto_mode=false"));
        assert!(output.contains("trusted_for_auto_mode=true"));
        assert!(output.contains("path=<inline-or-managed>"));
    }

    #[test]
    fn config_get_known_key() {
        let api = ApiConfig::new("auto").unwrap();
        let project = ProjectConfig::new("en", api).unwrap();
        let mut context = CliContext::snapshot();
        context.runtime_config = ResolvedConfig::new(project, Vec::new());
        let output = render_config_get(&context, "language").unwrap();
        assert!(output.contains("language=en"));
    }

    #[test]
    fn config_get_missing_key_errors() {
        let context = CliContext::snapshot();
        assert!(render_config_get(&context, "not.a.real.key").is_err());
    }

    #[test]
    fn config_first_save_defaults_to_user_settings_not_workspace() {
        let root =
            std::env::temp_dir().join(format!("poem-cli-first-save-{}", uuid::Uuid::new_v4()));
        let config_home = root.join("home-poem");
        std::fs::create_dir_all(root.join("workspace")).unwrap();
        let _env = crate::test_env::EnvVarGuard::set_many([
            ("POEM_CONFIG_DIR", config_home.clone()),
            ("USERPROFILE", root.clone()),
            ("HOME", root.clone()),
        ]);
        let mut context = CliContext::snapshot().with_workspace_root(root.join("workspace"));
        let output = set_config(&mut context, "language".into(), "en".into()).unwrap();
        assert!(config_home.join("settings.json").is_file());
        assert!(!root.join("workspace/.poem/settings.local.json").exists());
        assert!(output.contains(&format!(
            "config_path={}",
            poem_config::loader::user_settings_file_path().display()
        )));
        assert_eq!(context.runtime_config.project.language, "en-US");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn config_explicit_local_source_still_writes_workspace() {
        let root =
            std::env::temp_dir().join(format!("poem-cli-explicit-local-{}", uuid::Uuid::new_v4()));
        let config_home = root.join("home-poem");
        std::fs::create_dir_all(root.join("workspace")).unwrap();
        let _env = crate::test_env::EnvVarGuard::set_many([
            ("POEM_CONFIG_DIR", config_home.clone()),
            ("USERPROFILE", root.clone()),
            ("HOME", root.clone()),
        ]);
        let mut context = CliContext::snapshot().with_workspace_root(root.join("workspace"));
        set_config_with_source(&mut context, "language".into(), "en".into(), Some("local"))
            .unwrap();
        assert!(root.join("workspace/.poem/settings.local.json").is_file());
        assert!(!config_home.join("settings.json").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn config_reset_permission_mode_restores_runtime_default_after_persist() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-config-reset-permission-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_path = root.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{"language":"zh","permissionMode":"acceptEdits"}"#,
        )
        .unwrap();

        // 创建备份目录
        let backup_dir = root.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        let _env = crate::test_env::EnvVarGuard::set("POEM_CONFIG_DIR", &root);

        let mut project = ProjectConfig::default();
        project.permission_mode = "acceptEdits".to_string();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.runtime_config = ResolvedConfig::new(project, vec![config_path.clone()]);
        context.runtime_config.permission_mode = "acceptEdits".to_string();
        context
            .config
            .insert("permissionMode".to_string(), "acceptEdits".to_string());

        let output =
            reset_config_with_source(&mut context, "permissionMode", Some("project")).unwrap();

        assert!(output.contains("config: set ok"));
        assert!(output.contains("settings_source=project"));
        assert_eq!(context.runtime_config.permission_mode, "ask");
        assert_eq!(context.runtime_config.project.permission_mode, "ask");
        assert_eq!(
            context.config.get("permissionMode").map(String::as_str),
            Some("ask")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(persisted.get("permissionMode").is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    /// Holds the process env lock and restores every variable it touched on drop,
    /// so a panicking test cannot leak `POEM_CONFIG_DIR` or inherited base URLs.
    struct HermeticConfigEnv {
        previous: Vec<(&'static str, Option<std::ffi::OsString>)>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl HermeticConfigEnv {
        /// Every variable `poem_config::EnvConfig::from_map` reads for api key/base URL,
        /// plus the config dir override. An inherited API key makes `from_map` synthesize
        /// a default base URL, so the key variables must be cleared too.
        const CLEARED_VARS: [&'static str; 9] = [
            "POEMAI_API_KEY",
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "POEMAI_BASE_URL",
            "ANTHROPIC_BASE_URL",
            "POEM_BASE_URL",
            "CLAUDE_BASE_URL",
            "API_TIMEOUT_MS",
            "POEMAI_TIMEOUT",
        ];

        fn new() -> Self {
            let lock = crate::test_env::lock();
            let previous = std::iter::once("POEM_CONFIG_DIR")
                .chain(Self::CLEARED_VARS)
                .map(|key| {
                    let old = std::env::var_os(key);
                    // SAFETY: serialized by the env lock held in `_lock`.
                    unsafe { std::env::remove_var(key) };
                    (key, old)
                })
                .collect();
            Self {
                previous,
                _lock: lock,
            }
        }
    }

    impl Drop for HermeticConfigEnv {
        fn drop(&mut self) {
            for (key, old) in self.previous.drain(..).rev() {
                // SAFETY: serialized by the env lock held in `_lock`.
                unsafe {
                    match old {
                        Some(value) => std::env::set_var(key, value),
                        None => std::env::remove_var(key),
                    }
                }
            }
        }
    }

    #[test]
    fn config_reset_synced_runtime_keys_restore_default_snapshot() {
        let _env_guard = HermeticConfigEnv::new();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-config-reset-runtime-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let config_path = root.join(".poemrc.json");
        std::fs::write(
            &config_path,
            r#"{"language":"en","uiMode":"json","diffTool":"terminal","api":{"baseUrl":"https://example.invalid"}}"#,
        )
        .unwrap();

        // 创建备份目录
        let backup_dir = root.join("backups");
        std::fs::create_dir_all(&backup_dir).unwrap();
        // SAFETY: 测试中设置环境变量是安全的，因为已获取全局测试锁
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &root);
        }

        let mut project = ProjectConfig::default();
        project.language = "en".to_string();
        project.ui_mode = "json".to_string();
        project.diff_tool = "terminal".to_string();
        project.api.base_url = Some("https://example.invalid".to_string());
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.runtime_config = ResolvedConfig::new(project, vec![config_path.clone()]);
        context.runtime_config.ui_mode = "json".to_string();
        context
            .config
            .insert("language".to_string(), "en".to_string());
        context
            .config
            .insert("ui_mode".to_string(), "json".to_string());

        reset_config_with_source(&mut context, "language", Some("project")).unwrap();
        reset_config_with_source(&mut context, "uiMode", Some("project")).unwrap();
        reset_config_with_source(&mut context, "diffTool", Some("project")).unwrap();
        reset_config_with_source(&mut context, "api.baseUrl", Some("project")).unwrap();

        assert_eq!(context.runtime_config.project.language, "zh-CN");
        assert_eq!(
            context.config.get("language").map(String::as_str),
            Some("zh-CN")
        );
        assert_eq!(context.runtime_config.ui_mode, "tui");
        assert_eq!(context.runtime_config.project.ui_mode, "tui");
        assert_eq!(
            context.config.get("ui_mode").map(String::as_str),
            Some("tui")
        );
        assert_eq!(context.runtime_config.project.diff_tool, "auto");
        assert_eq!(context.runtime_config.project.api.base_url, None);
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&config_path).unwrap()).unwrap();
        assert!(persisted.get("language").is_none());
        assert!(persisted.get("uiMode").is_none());
        assert!(persisted.get("diffTool").is_none());
        assert!(persisted["api"].get("baseUrl").is_none());
        // SAFETY: 测试中移除环境变量是安全的
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn config_validation_passes() {
        let mut config = BTreeMap::new();
        config.insert("theme".to_string(), "dark".to_string());
        let rules = default_validation_rules();
        let errors = validate_config(&config, &rules);
        assert!(errors.is_empty());
    }
}
