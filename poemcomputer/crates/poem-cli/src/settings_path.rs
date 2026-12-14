//! 可写 settings 文件路径解析。
//!
//! 对齐旧版 user/project settings source 发现语义，供 `/config`、`/model`、`/effort` 等命令持久化。

use crate::CliContext;
use poem_config::ResolvedSettingSourceKind;
use poem_i18n::{t, t_with_params};
use std::path::PathBuf;

/// 解析未显式指定 source 时 `config set` / `config reset` 等命令的默认目标文件。
///
/// 默认写入全局用户级 settings（`~/.poem/settings.json`）；仅当 source filter 禁止 user 层时，
/// 才回退到工作区本地层（local，其次 project）。显式来源由调用方另行解析。
/// 辅助 MCP / flag 文件永远不因 loaded_files 顺序成为写入目标。
pub fn writable_config_file_for_set(context: &CliContext) -> Option<PathBuf> {
    let filter = context.runtime_config.setting_source_filter.as_deref();
    if poem_config::SettingSource::is_allowed(filter, poem_config::SettingSource::User) {
        writable_user_settings_path(context)
    } else if poem_config::SettingSource::is_allowed(filter, poem_config::SettingSource::Local) {
        Some(poem_config::loader::editable_local_settings_path(
            &context.workspace_root,
        ))
    } else if poem_config::SettingSource::is_allowed(filter, poem_config::SettingSource::Project) {
        poem_config::discover_project_config(&context.workspace_root).or_else(|| {
            Some(poem_config::loader::project_settings_file_path(
                &context.workspace_root,
            ))
        })
    } else {
        None
    }
}

/// 可写的全局 user settings 路径。
pub fn writable_user_settings_path(context: &CliContext) -> Option<PathBuf> {
    context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
        .and_then(|source| source.path.clone())
        .or_else(default_user_settings_path)
}

fn default_user_settings_path() -> Option<PathBuf> {
    Some(poem_config::loader::user_settings_file_path())
}

/// 将 `poem-config` 错误映射为 CLI 配置错误，附加已加载配置文件路径便于排查。
pub fn map_config_error(error: poem_config::ConfigError) -> crate::CliError {
    crate::CliError::Config {
        reason: error.to_string(),
    }
}

/// 将 `poem-config` 错误映射为 CLI 配置错误，并附加上下文中的配置文件路径。
///
/// `context` 用于读取 `loaded_files`；当存在已加载配置文件时，在错误原因末尾
/// 追加完整路径，方便用户定位是哪个文件出问题。
pub fn map_config_error_with_paths(
    error: poem_config::ConfigError,
    context: &CliContext,
) -> crate::CliError {
    let config_paths = context
        .runtime_config
        .loaded_files
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let hint = if config_paths.is_empty() {
        t("settings.noConfigFile")
    } else {
        t_with_params("settings.configFilePath", &[("paths", &config_paths)])
    };
    crate::CliError::Config {
        reason: format!("{}{}", error, hint),
    }
}

/// Rebuild effective settings after every commit instead of editing selected
/// snapshot fields. Preserve command-line overlays and source filters.
pub fn reload_context_after_settings_commit(
    context: &mut CliContext,
) -> Result<(), crate::CliError> {
    poem_config::clear_global_cache();
    let user = context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
        .and_then(|source| source.path.clone());
    let env = poem_config::EnvConfig::from_map(&std::env::vars().collect());
    let mut overrides = context.runtime_config_overrides.clone();
    if overrides.setting_sources.is_none() {
        overrides.setting_sources = context.runtime_config.setting_source_filter.clone();
    }
    let resolved = if let Some(user) = user {
        poem_config::load_runtime_config_with_user_settings_path(
            &context.workspace_root,
            None,
            env,
            overrides,
            Some(user),
        )
    } else {
        poem_config::load_runtime_config(&context.workspace_root, None, env, overrides)
    }
    .map_err(map_config_error)?;
    context
        .config
        .insert("language".into(), resolved.project.language.clone());
    context.config.insert(
        "model".into(),
        resolved.project.api.model.clone().unwrap_or_default(),
    );
    context
        .config
        .insert("provider".into(), resolved.provider.clone());
    context
        .config
        .insert("permissionMode".into(), resolved.permission_mode.clone());
    context
        .config
        .insert("ui_mode".into(), resolved.ui_mode.clone());
    if let Some(theme) = &resolved.project.theme {
        context.config.insert("theme".into(), theme.clone());
    } else {
        context.config.remove("theme");
    }
    context.timeout =
        std::time::Duration::from_millis(resolved.project.api.timeout_ms.unwrap_or(300000));
    context.runtime_config = resolved;
    crate::startup_language::apply_resolved_language(&context.runtime_config);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::{ProjectConfig, ResolvedConfig};

    #[test]
    fn writable_config_defaults_to_user_settings() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set_many([
            ("POEM_CONFIG_DIR", temp.path().join("cfg")),
            ("USERPROFILE", temp.path().to_path_buf()),
            ("HOME", temp.path().to_path_buf()),
        ]);
        let mut context = crate::CliContext::snapshot();
        context.workspace_root = temp.path().join("workspace");
        let path = PathBuf::from("/tmp/project/.poemrc.json");
        context.runtime_config = ResolvedConfig::new(ProjectConfig::default(), vec![path.clone()]);
        assert_eq!(
            writable_config_file_for_set(&context),
            Some(poem_config::loader::user_settings_file_path())
        );
        assert!(
            !poem_config::loader::editable_local_settings_path(&context.workspace_root).exists()
        );
    }

    #[test]
    fn writable_config_falls_back_to_workspace_when_user_source_disabled() {
        let temp = tempfile::tempdir().unwrap();
        let _env = crate::test_env::EnvVarGuard::set_many([
            ("POEM_CONFIG_DIR", temp.path().join("cfg")),
            ("USERPROFILE", temp.path().to_path_buf()),
            ("HOME", temp.path().to_path_buf()),
        ]);
        let mut context = crate::CliContext::snapshot();
        context.workspace_root = temp.path().join("workspace");
        context.runtime_config.setting_source_filter =
            Some(vec![poem_config::SettingSource::Local]);
        assert_eq!(
            writable_config_file_for_set(&context),
            Some(poem_config::loader::editable_local_settings_path(
                &context.workspace_root
            ))
        );
    }
}
