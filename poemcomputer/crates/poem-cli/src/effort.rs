use crate::{CliContext, CliError};
use poem_config::ResolvedSettingSourceKind;
use poem_config::commands::persist_legacy_effort_level;
use poem_i18n::{t, t_with_params};
use std::path::PathBuf;

const VALID_LEVELS: &[&str] = &["low", "medium", "high", "max", "auto", "unset"];
const HELP_ARGS: &[&str] = &["help", "-h", "--help"];
const STATUS_ARGS: &[&str] = &["current", "status"];

/// 渲染 effort 命令输出。
///
/// `context` 是 CLI 上下文；`level` 是可选推理力度级别。
/// 返回值展示当前推理力度快照，或按旧 TS `/effort` 语义更新 user settings / 会话状态。
pub fn render_effort(context: &mut CliContext, level: Option<&str>) -> Result<String, CliError> {
    match level
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_lowercase)
    {
        Some(level_name) if HELP_ARGS.contains(&level_name.as_str()) => Ok(render_effort_help()),
        Some(level_name) if STATUS_ARGS.contains(&level_name.as_str()) => {
            render_current_effort(context)
        }
        Some(level_name) => {
            if !VALID_LEVELS.contains(&level_name.as_str()) {
                return Ok(format!(
                    "Invalid argument: {level_name}. Valid options are: low, medium, high, max, auto"
                ));
            }
            apply_effort_level(context, &level_name)
        }
        None => render_current_effort(context),
    }
}

fn apply_effort_level(context: &mut CliContext, level_name: &str) -> Result<String, CliError> {
    if matches!(level_name, "auto" | "unset") {
        let settings_path =
            writable_user_settings_path(context).ok_or_else(|| CliError::Config {
                reason: t("cli.effort.autoRequiresWritableSettings"),
            })?;
        persist_legacy_effort_level(&settings_path, None).map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
        context.runtime_config.project.effort_level = None;
        context.config.remove("effort");

        if let Some(Some(env_value)) = effort_env_override() {
            if !matches!(env_value.as_str(), "auto" | "unset") {
                return Ok(format!(
                    "Cleared effort from settings, but POEM_CODE_EFFORT_LEVEL={} still controls this session\nconfig_persisted=true\nconfig_path={}",
                    env_value,
                    settings_path.display()
                ));
            }
        }

        return Ok(format!(
            "Effort level set to auto\nconfig_persisted=true\nconfig_path={}",
            settings_path.display()
        ));
    }

    let persistable = to_persistable_effort(level_name);
    let settings_path = if let Some(persistable) = persistable {
        let settings_path =
            writable_user_settings_path(context).ok_or_else(|| CliError::Config {
                reason: t_with_params(
                    "cli.effort.levelRequiresWritableSettings",
                    &[("level", level_name)],
                ),
            })?;
        persist_legacy_effort_level(&settings_path, Some(persistable)).map_err(|error| {
            CliError::Config {
                reason: error.to_string(),
            }
        })?;
        Some(settings_path)
    } else {
        None
    };
    context.runtime_config.project.effort_level = Some(level_name.to_string());
    context
        .config
        .insert("effort".to_string(), level_name.to_string());

    if let Some(Some(env_value)) = effort_env_override()
        && env_value.as_str() != level_name
    {
        if persistable.is_some() {
            return Ok(format!(
                "POEM_CODE_EFFORT_LEVEL={} overrides this session - clear it and {level_name} takes over\nconfig_persisted=true\nconfig_path={}",
                env_value,
                settings_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_else(|| "<session-only>".to_string())
            ));
        }
        return Ok(format!(
            "Not applied: POEM_CODE_EFFORT_LEVEL={} overrides effort this session, and {level_name} is session-only (nothing saved)\nconfig_persisted=false",
            env_value
        ));
    }

    let suffix = if persistable.is_some() {
        String::new()
    } else {
        " (this session only)".to_string()
    };
    let mut lines = vec![format!(
        "Set effort level to {level_name}{suffix}: {}",
        effort_value_description(level_name)
    )];
    if let Some(settings_path) = settings_path {
        lines.push("config_persisted=true".to_string());
        lines.push(format!("config_path={}", settings_path.display()));
    } else {
        lines.push("config_persisted=false".to_string());
    }
    Ok(lines.join("\n"))
}

fn render_current_effort(context: &CliContext) -> Result<String, CliError> {
    let app_state = current_effort_level(context);
    match effort_env_override().flatten() {
        Some(value) if value == "auto" || value == "unset" => Ok(
            "Effort level: auto (env override disables persisted effort for this session)"
                .to_string(),
        ),
        Some(value) if matches!(value.as_str(), "low" | "medium" | "high" | "max") => Ok(format!(
            "Current effort level: {value} ({}) (from POEM_CODE_EFFORT_LEVEL)",
            effort_value_description(&value)
        )),
        Some(value) if !value.is_empty() => Err(CliError::Config {
            reason: format!(
                "effort: fail-closed\ncurrent_snapshot={}\nwarning=POEM_CODE_EFFORT_LEVEL has unsupported value {value}",
                app_state.as_deref().unwrap_or("auto")
            ),
        }),
        _ => match app_state {
            Some(value) => Ok(format!(
                "Current effort level: {value} ({})",
                effort_value_description(&value)
            )),
            None => Ok(format!(
                "Effort level: auto (currently {})",
                displayed_effort_level(context)
            )),
        },
    }
}

fn current_effort_level(context: &CliContext) -> Option<String> {
    context
        .runtime_config
        .project
        .effort_level
        .clone()
        .or_else(|| context.config.get("effort").cloned())
}

fn displayed_effort_level(context: &CliContext) -> &'static str {
    let model = context
        .runtime_config
        .project
        .api
        .model
        .as_ref()
        .or_else(|| context.config.get("model"))
        .map(String::as_str)
        .unwrap_or_default()
        .to_lowercase();
    if model.contains("opus-4-6") {
        "medium"
    } else {
        "high"
    }
}

fn to_persistable_effort(level_name: &str) -> Option<&str> {
    match level_name {
        "low" | "medium" | "high" => Some(level_name),
        "max" if std::env::var("USER_TYPE").ok().as_deref() == Some("ant") => Some(level_name),
        _ => None,
    }
}

fn effort_value_description(level_name: &str) -> &'static str {
    match level_name {
        "low" => "Quick, straightforward implementation with minimal overhead",
        "medium" => "Balanced approach with standard implementation and testing",
        "high" => "Comprehensive implementation with extensive testing and documentation",
        "max" => "Maximum capability with deepest reasoning (Opus 4.6 only)",
        _ => "Balanced approach with standard implementation and testing",
    }
}

fn effort_env_override() -> Option<Option<String>> {
    std::env::var("POEM_CODE_EFFORT_LEVEL").ok().map(|value| {
        let normalized = value.trim().to_lowercase();
        if normalized.is_empty() {
            None
        } else {
            Some(normalized)
        }
    })
}

fn writable_user_settings_path(context: &CliContext) -> Option<PathBuf> {
    context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
        .and_then(|source| source.path.clone())
        .or_else(|| {
            std::env::var_os("POEM_CONFIG_DIR")
                .map(PathBuf::from)
                .map(|dir| dir.join("settings.json"))
        })
}

fn render_effort_help() -> String {
    "Usage: /effort [low|medium|high|max|auto]\n\nEffort levels:\n- low: Quick, straightforward implementation\n- medium: Balanced approach with standard testing\n- high: Comprehensive implementation with extensive testing\n- max: Maximum capability with deepest reasoning (Opus 4.6 only)\n- auto: Use the default effort level for your model".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use poem_config::{
        ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
    };

    #[test]
    fn effort_shows_current() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
        }
        let mut context = CliContext::snapshot();
        let output = render_effort(&mut context, None).unwrap();
        assert_eq!(output, "Effort level: auto (currently high)");
    }

    #[test]
    fn effort_auto_shows_opus_default_like_ts_displayed_level() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
        }
        let mut context = CliContext::snapshot();
        context.runtime_config.project.api.model = Some("claude-opus-4-6".to_string());

        let output = render_effort(&mut context, Some("status")).unwrap();

        assert_eq!(output, "Effort level: auto (currently medium)");
    }

    #[test]
    fn effort_status_reads_structured_runtime_effort_like_ts_app_state() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
        }
        let mut context = CliContext::snapshot();
        context.runtime_config.project.effort_level = Some("high".to_string());
        context
            .config
            .insert("effort".to_string(), "low".to_string());

        let output = render_effort(&mut context, Some("status")).unwrap();

        assert_eq!(
            output,
            "Current effort level: high (Comprehensive implementation with extensive testing and documentation)"
        );
    }

    #[test]
    fn effort_setting_persists_user_settings_like_ts() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
            std::env::remove_var("USER_TYPE");
        }
        let dir = temp_dir("poem-cli-effort-high");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);

        let output = render_effort(&mut context, Some("high")).unwrap();

        assert!(output.contains("Set effort level to high"));
        assert!(output.contains("config_persisted=true"));
        assert_eq!(
            context.config.get("effort").map(String::as_str),
            Some("high")
        );
        assert_eq!(
            context.runtime_config.project.effort_level.as_deref(),
            Some("high")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["effortLevel"], "high");
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn effort_auto_removes_persisted_setting_like_ts() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
            std::env::remove_var("USER_TYPE");
        }
        let dir = temp_dir("poem-cli-effort-auto");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"effortLevel":"medium","unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);
        context
            .config
            .insert("effort".to_string(), "medium".to_string());

        let output = render_effort(&mut context, Some("auto")).unwrap();

        assert!(output.contains("Effort level set to auto"));
        assert_eq!(context.config.get("effort"), None);
        assert_eq!(context.runtime_config.project.effort_level, None);
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert!(persisted.get("effortLevel").is_none());
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn effort_max_is_session_only_for_non_ant_like_ts() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
            std::env::remove_var("USER_TYPE");
        }
        let dir = temp_dir("poem-cli-effort-max-session");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);

        let output = render_effort(&mut context, Some("max")).unwrap();

        assert!(output.contains("this session only"));
        assert!(output.contains("config_persisted=false"));
        assert_eq!(
            context.config.get("effort").map(String::as_str),
            Some("max")
        );
        assert_eq!(
            context.runtime_config.project.effort_level.as_deref(),
            Some("max")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert!(persisted.get("effortLevel").is_none());
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn effort_max_persists_for_ant_like_ts() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
            std::env::set_var("USER_TYPE", "ant");
        }
        let dir = temp_dir("poem-cli-effort-max-ant");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = context_with_user_settings_path(&settings_path);

        let output = render_effort(&mut context, Some("max")).unwrap();

        assert!(output.contains("Set effort level to max"));
        assert!(output.contains("config_persisted=true"));
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["effortLevel"], "max");
        assert_eq!(persisted["unknown"]["keep"], true);
        unsafe {
            std::env::remove_var("USER_TYPE");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn effort_rejects_invalid() {
        let mut context = CliContext::snapshot();
        let output = render_effort(&mut context, Some("invalid")).unwrap();
        assert_eq!(
            output,
            "Invalid argument: invalid. Valid options are: low, medium, high, max, auto"
        );
    }

    #[test]
    fn effort_setting_does_not_mutate_snapshot_when_persistence_unavailable() {
        let _no_config_dir =
            crate::test_env::EnvVarGuard::unset_many(&["POEM_CONFIG_DIR", "CLAUDE_CONFIG_DIR"]);
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
            std::env::remove_var("USER_TYPE");
        }
        let mut context = CliContext::snapshot();

        let error = render_effort(&mut context, Some("high")).unwrap_err();

        assert!(error.to_string().contains("effort high requires writable"));
        assert!(!context.config.contains_key("effort"));
    }

    #[test]
    fn effort_auto_does_not_mutate_snapshot_when_persistence_unavailable() {
        let _no_config_dir =
            crate::test_env::EnvVarGuard::unset_many(&["POEM_CONFIG_DIR", "CLAUDE_CONFIG_DIR"]);
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
            std::env::remove_var("USER_TYPE");
        }
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("effort".to_string(), "medium".to_string());

        let error = render_effort(&mut context, Some("auto")).unwrap_err();

        assert!(error.to_string().contains("effort auto requires writable"));
        assert_eq!(
            context.config.get("effort").map(String::as_str),
            Some("medium")
        );
    }

    #[test]
    fn effort_help_matches_ts_command() {
        let mut context = CliContext::snapshot();
        let output = render_effort(&mut context, Some("--help")).unwrap();
        assert!(output.contains("Usage: /effort"));
    }

    #[test]
    fn effort_status_honors_env_override() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::set_var("POEM_CODE_EFFORT_LEVEL", "high");
        }
        let mut context = CliContext::snapshot();
        let output = render_effort(&mut context, Some("status")).unwrap();
        assert_eq!(
            output,
            "Current effort level: high (Comprehensive implementation with extensive testing and documentation) (from POEM_CODE_EFFORT_LEVEL)"
        );
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
        }
    }

    #[test]
    fn effort_status_rejects_unsupported_env_override() {
        let _guard = crate::test_env::lock();
        unsafe {
            std::env::set_var("POEM_CODE_EFFORT_LEVEL", "extreme");
        }
        let mut context = CliContext::snapshot();
        let error = render_effort(&mut context, Some("status")).unwrap_err();
        assert!(error.to_string().contains("effort: fail-closed"));
        assert!(error.to_string().contains("unsupported value extreme"));
        unsafe {
            std::env::remove_var("POEM_CODE_EFFORT_LEVEL");
        }
    }

    fn context_with_user_settings_path(settings_path: &std::path::Path) -> CliContext {
        let mut context = CliContext::snapshot();
        context.runtime_config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(settings_path.to_path_buf()),
            )],
        );
        context
    }

    fn temp_dir(prefix: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
