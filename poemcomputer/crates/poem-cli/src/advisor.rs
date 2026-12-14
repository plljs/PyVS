//! Advisor 命令。
//!
//! 此模块对应旧版 `/advisor` 本地命令边界。该命令
//! 修改当前会话快照，并通过旧版 userSettings 文件持久化 `advisorModel`。

use crate::{CliContext, CliError};
use poem_config::ResolvedSettingSourceKind;
use poem_config::commands::persist_legacy_advisor_model;
use poem_i18n::{t, t_with_params};
use std::path::PathBuf;

/// 渲染旧版 `/advisor` 本地命令。
pub fn render_advisor(context: &mut CliContext, arg: Option<&str>) -> Result<String, CliError> {
    if !can_user_configure_advisor(context) {
        return Err(CliError::Config {
            reason: t("cli.advisor.notEnabled"),
        });
    }

    let arg = arg.unwrap_or_default().trim().to_ascii_lowercase();
    let base_model = current_base_model(context);

    if arg.is_empty() {
        let current = current_advisor_model(context);
        return Ok(match current {
            None => {
                "Advisor: not set\nUse \"/advisor <model>\" to enable (e.g. \"/advisor opus\")."
                    .to_string()
            }
            Some(current) if !model_supports_advisor(&base_model) => {
                format!(
                    "Advisor: {current} (inactive)\nThe current model ({base_model}) does not support advisors."
                )
            }
            Some(current) => {
                format!(
                    "Advisor: {current}\nUse \"/advisor unset\" to disable or \"/advisor <model>\" to change."
                )
            }
        });
    }

    if arg == "unset" || arg == "off" {
        let previous = current_advisor_model(context);
        let settings_path =
            writable_user_settings_path(context).ok_or_else(|| CliError::Config {
                reason: t("cli.advisor.unsetRequiresUserSettings"),
            })?;
        persist_legacy_advisor_model(&settings_path, None).map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
        context.runtime_config.project.advisor_model = None;
        context.config.remove("advisorModel");
        return Ok(match previous {
            Some(previous) => format!(
                "Advisor disabled (was {previous}).\nconfig_persisted=true\nconfig_path={}",
                settings_path.display()
            ),
            None => format!(
                "Advisor already unset.\nconfig_persisted=true\nconfig_path={}",
                settings_path.display()
            ),
        });
    }

    let resolved = parse_user_specified_model(&arg);
    if let Err(error) = validate_advisor_model_name(&resolved) {
        return Ok(error.to_string());
    }
    if !is_valid_advisor_model(&resolved) {
        return Ok(format!(
            "The model {arg} ({resolved}) cannot be used as an advisor"
        ));
    }
    let normalized = normalize_model_string_for_api(&arg);

    let settings_path = writable_user_settings_path(context).ok_or_else(|| CliError::Config {
        reason: t_with_params(
            "cli.advisor.setRequiresUserSettings",
            &[("model", normalized.as_str())],
        ),
    })?;
    persist_legacy_advisor_model(&settings_path, Some(&normalized)).map_err(|error| {
        CliError::Config {
            reason: error.to_string(),
        }
    })?;
    context.runtime_config.project.advisor_model = Some(normalized.clone());
    context
        .config
        .insert("advisorModel".to_string(), normalized.clone());

    if model_supports_advisor(&base_model) {
        Ok(format!(
            "Advisor set to {normalized}.\nconfig_persisted=true\nconfig_path={}",
            settings_path.display()
        ))
    } else {
        Ok(format!(
            "Advisor set to {normalized}.\nNote: Your current model ({base_model}) does not support advisors. Switch to a supported model to use the advisor.\nconfig_persisted=true\nconfig_path={}",
            settings_path.display()
        ))
    }
}

fn can_user_configure_advisor(context: &CliContext) -> bool {
    config_bool(context, "advisor.enabled") && config_bool(context, "advisor.canUserConfigure")
}

fn config_bool(context: &CliContext, key: &str) -> bool {
    context
        .config
        .get(key)
        .is_some_and(|value| matches!(value.as_str(), "1" | "true" | "yes" | "on"))
}

fn current_base_model(context: &CliContext) -> String {
    context
        .runtime_config
        .project
        .api
        .model
        .clone()
        .or_else(|| context.config.get("model").cloned())
        .unwrap_or_else(|| "poem-default".to_string())
}

fn current_advisor_model(context: &CliContext) -> Option<String> {
    context
        .runtime_config
        .project
        .advisor_model
        .clone()
        .or_else(|| context.config.get("advisorModel").cloned())
}

fn normalize_model_string_for_api(model: &str) -> String {
    model.replace("[1m]", "").replace("[2m]", "")
}

fn parse_user_specified_model(model: &str) -> String {
    let trimmed = model.trim().to_ascii_lowercase();
    let (base, suffix) = if let Some(base) = trimmed.strip_suffix("[1m]") {
        (base.trim(), "[1m]")
    } else if let Some(base) = trimmed.strip_suffix("[2m]") {
        (base.trim(), "[2m]")
    } else {
        (trimmed.as_str(), "")
    };

    let resolved = match base {
        "opus" => "claude-opus-4-6",
        "sonnet" => "claude-sonnet-4-6",
        "best" => "claude-opus-4-6",
        "opusplan" => "claude-sonnet-4-6",
        other => other,
    };

    format!("{resolved}{suffix}")
}

fn validate_advisor_model_name(model: &str) -> Result<(), CliError> {
    if model.trim().is_empty() {
        return Err(CliError::Config {
            reason: t("cli.advisor.modelEmpty"),
        });
    }
    Ok(())
}

fn model_supports_advisor(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model.contains("opus-4-6")
        || model.contains("sonnet-4-6")
        || std::env::var("USER_TYPE").ok().as_deref() == Some("ant")
}

fn is_valid_advisor_model(model: &str) -> bool {
    model_supports_advisor(model)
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

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::{
        ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
    };
    use std::ffi::OsString;
    use std::sync::MutexGuard;

    fn enabled_context() -> CliContext {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("advisor.enabled".to_string(), "true".to_string());
        context
            .config
            .insert("advisor.canUserConfigure".to_string(), "true".to_string());
        context
            .config
            .insert("model".to_string(), "claude-sonnet-4-6".to_string());
        context.runtime_config.project.api.model = Some("claude-sonnet-4-6".to_string());
        context
    }

    #[test]
    fn advisor_default_gate_matches_ts_hidden_command() {
        let mut context = CliContext::snapshot();
        let error = render_advisor(&mut context, None).unwrap_err();
        assert!(error.to_string().contains("Advisor is not enabled"));
    }

    #[test]
    fn advisor_status_matches_legacy_text() {
        let mut context = enabled_context();
        assert_eq!(
            render_advisor(&mut context, None).unwrap(),
            "Advisor: not set\nUse \"/advisor <model>\" to enable (e.g. \"/advisor opus\")."
        );

        context
            .config
            .insert("advisorModel".to_string(), "claude-opus-4-6".to_string());
        assert_eq!(
            render_advisor(&mut context, None).unwrap(),
            "Advisor: claude-opus-4-6\nUse \"/advisor unset\" to disable or \"/advisor <model>\" to change."
        );
    }

    #[test]
    fn advisor_status_reads_structured_runtime_advisor_model_like_ts_app_state() {
        let mut context = enabled_context();
        context.runtime_config.project.advisor_model = Some("claude-opus-4-6".to_string());
        context
            .config
            .insert("advisorModel".to_string(), "claude-sonnet-4-6".to_string());

        let output = render_advisor(&mut context, None).unwrap();

        assert_eq!(
            output,
            "Advisor: claude-opus-4-6\nUse \"/advisor unset\" to disable or \"/advisor <model>\" to change."
        );
    }

    #[test]
    fn advisor_unset_persists_user_settings_like_ts() {
        let mut context = enabled_context();
        let dir = temp_dir("poem-cli-advisor-unset");
        let _config_home = TestEnvVarGuard::set("POEM_CONFIG_DIR", dir.join("config-home"));
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"advisorModel":"claude-opus-4-6","unknown":{"keep":true}}"#,
        )
        .unwrap();
        inject_user_settings_path(&mut context, &settings_path);
        context
            .config
            .insert("advisorModel".to_string(), "claude-opus-4-6".to_string());
        context.runtime_config.project.advisor_model = Some("claude-opus-4-6".to_string());

        let output = render_advisor(&mut context, Some("unset")).unwrap();

        assert!(output.contains("Advisor disabled (was claude-opus-4-6)."));
        assert!(output.contains("config_persisted=true"));
        assert_eq!(context.config.get("advisorModel"), None);
        assert_eq!(context.runtime_config.project.advisor_model, None);
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert!(persisted.get("advisorModel").is_none());
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn advisor_set_persists_user_settings_like_ts() {
        let mut context = enabled_context();
        let dir = temp_dir("poem-cli-advisor-set");
        let _config_home = TestEnvVarGuard::set("POEM_CONFIG_DIR", dir.join("config-home"));
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"unknown":{"keep":true}}"#,
        )
        .unwrap();
        inject_user_settings_path(&mut context, &settings_path);

        let output = render_advisor(&mut context, Some("opus")).unwrap();

        assert!(output.contains("Advisor set to opus."));
        assert!(output.contains("config_persisted=true"));
        assert_eq!(
            context.config.get("advisorModel").map(String::as_str),
            Some("opus")
        );
        assert_eq!(
            context.runtime_config.project.advisor_model.as_deref(),
            Some("opus")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["advisorModel"], "opus");
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn advisor_set_warns_when_base_model_does_not_support_advisors_like_ts() {
        let mut context = enabled_context();
        context.runtime_config.project.api.model = Some("gpt-4".to_string());
        let dir = temp_dir("poem-cli-advisor-inactive");
        let _config_home = TestEnvVarGuard::set("POEM_CONFIG_DIR", dir.join("config-home"));
        let settings_path = dir.join("settings.json");
        inject_user_settings_path(&mut context, &settings_path);

        let output = render_advisor(&mut context, Some("sonnet")).unwrap();

        assert!(output.contains("Advisor set to sonnet."));
        assert!(output.contains("current model (gpt-4) does not support advisors"));
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["advisorModel"], "sonnet");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn advisor_set_strips_context_suffix_like_ts_normalize_model_string_for_api() {
        let mut context = enabled_context();
        let dir = temp_dir("poem-cli-advisor-1m");
        let _config_home = TestEnvVarGuard::set("POEM_CONFIG_DIR", dir.join("config-home"));
        let settings_path = dir.join("settings.json");
        inject_user_settings_path(&mut context, &settings_path);

        let output = render_advisor(&mut context, Some("opus[1m]")).unwrap();

        assert!(output.contains("Advisor set to opus."));
        assert_eq!(
            context.config.get("advisorModel").map(String::as_str),
            Some("opus")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["advisorModel"], "opus");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn advisor_accepts_static_model_aliases_like_ts_parse_user_specified_model() {
        for (input, persisted_alias) in [("best", "best"), ("opusplan", "opusplan")] {
            let mut context = enabled_context();
            let dir = temp_dir(&format!("poem-cli-advisor-alias-{input}"));
            let _config_home = TestEnvVarGuard::set("POEM_CONFIG_DIR", dir.join("config-home"));
            let settings_path = dir.join("settings.json");
            inject_user_settings_path(&mut context, &settings_path);

            let output = render_advisor(&mut context, Some(input)).unwrap();

            assert!(output.contains(&format!("Advisor set to {persisted_alias}.")));
            assert_eq!(
                context.config.get("advisorModel").map(String::as_str),
                Some(persisted_alias)
            );
            let persisted: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
            assert_eq!(persisted["advisorModel"], persisted_alias);
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn advisor_rejects_model_that_cannot_be_advisor_like_ts() {
        let mut context = enabled_context();
        let output = render_advisor(&mut context, Some("gpt-4")).unwrap();
        assert_eq!(
            output,
            "The model gpt-4 (gpt-4) cannot be used as an advisor"
        );
        assert!(!context.config.contains_key("advisorModel"));
    }

    #[test]
    fn advisor_set_does_not_mutate_snapshot_when_persistence_unavailable() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let mut context = enabled_context();

        let error = render_advisor(&mut context, Some("opus")).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("will not claim advisorModel was persisted")
        );
        assert!(!context.config.contains_key("advisorModel"));
    }

    #[test]
    fn advisor_unset_does_not_mutate_snapshot_when_persistence_unavailable() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let mut context = enabled_context();
        context
            .config
            .insert("advisorModel".to_string(), "claude-opus-4-6".to_string());

        let error = render_advisor(&mut context, Some("unset")).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("advisor unset requires writable")
        );
        assert_eq!(
            context.config.get("advisorModel").map(String::as_str),
            Some("claude-opus-4-6")
        );
    }

    fn inject_user_settings_path(context: &mut CliContext, settings_path: &std::path::Path) {
        let project = context.runtime_config.project.clone();
        context.runtime_config = ResolvedConfig::new_with_sources(
            project,
            vec![],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(settings_path.to_path_buf()),
            )],
        );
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

    struct TestEnvVarGuard {
        _lock: MutexGuard<'static, ()>,
        key: &'static str,
        previous: Option<OsString>,
    }

    impl TestEnvVarGuard {
        fn set(key: &'static str, value: PathBuf) -> Self {
            let lock = crate::test_env::lock();
            let previous = std::env::var_os(key);
            unsafe {
                std::env::set_var(key, value);
            }
            Self {
                _lock: lock,
                key,
                previous,
            }
        }
    }

    impl Drop for TestEnvVarGuard {
        fn drop(&mut self) {
            if let Some(previous) = self.previous.take() {
                unsafe {
                    std::env::set_var(self.key, previous);
                }
            } else {
                unsafe {
                    std::env::remove_var(self.key);
                }
            }
        }
    }
}
