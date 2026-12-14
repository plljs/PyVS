use crate::settings_path::{map_config_error, writable_user_settings_path};
use crate::{CliContext, CliError};
use poem_config::commands::{CommandOutput, config_reset, persist_legacy_bool_field};
use poem_i18n::{t, t_with_params};

pub(crate) const FAST_MODE_MODEL_ID: &str = "poem-opus-4-6";

fn is_truthy(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

pub(crate) fn fast_mode_supported_by_model(model: &str) -> bool {
    model.to_ascii_lowercase().contains("opus-4-6")
}

pub(crate) fn fast_mode_requested(context: &CliContext) -> bool {
    context.runtime_config.project.fast_mode == Some(true)
        || context
            .config
            .get("fast")
            .is_some_and(|value| value == "true")
}

pub(crate) fn fast_mode_unavailable_reason(context: &CliContext) -> Option<String> {
    if std::env::var("POEM_CODE_DISABLE_FAST_MODE")
        .ok()
        .as_deref()
        .is_some_and(is_truthy)
        || context
            .config
            .get("POEM_CODE_DISABLE_FAST_MODE")
            .is_some_and(|value| is_truthy(value))
    {
        return Some(t("cli.fast.disabledByEnv"));
    }
    let provider = context
        .runtime_config
        .project
        .api
        .effective_provider_name()
        .unwrap_or("anthropic")
        .to_ascii_lowercase();
    if matches!(
        provider.as_str(),
        "bedrock"
            | "aws-bedrock"
            | "vertex"
            | "google-vertex"
            | "foundry"
            | "azure"
            | "openai"
            | "ollama"
    ) {
        return Some(t_with_params(
            "cli.fast.providerUnsupported",
            &[("provider", provider.as_str())],
        ));
    }
    None
}

/// 渲染 fast 命令输出。
///
/// `context` 是 CLI 上下文；`toggle` 是可选开关值 (on/off/toggle)。
/// 返回值展示快速模式偏好，或按旧 TS `/fast on|off` 语义更新 user settings。
/// 对齐 TS `FastModePicker`：无参数时返回当前状态摘要。
pub fn render_fast(context: &mut CliContext, toggle: Option<&str>) -> Result<String, CliError> {
    let current = context.runtime_config.project.fast_mode.unwrap_or_else(|| {
        context
            .config
            .get("fast")
            .is_some_and(|value| value == "true")
    });
    match toggle
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_lowercase)
    {
        Some(value) if value == "on" => apply_fast_mode_preference(context, true),
        Some(value) if value == "off" => apply_fast_mode_preference(context, false),
        Some(value) if value == "toggle" => apply_fast_mode_preference(context, !current),
        Some(value) => Err(CliError::Config {
            reason: t_with_params("cli.unsupportedFastParam", &[("value", &value)]),
        }),
        None => {
            // 对齐 TS FastModePicker：无参数时返回当前状态
            let status = if current { "enabled" } else { "disabled" };
            let runtime_status = match poem_api::fast_mode::runtime_status() {
                poem_api::fast_mode::FastModeRuntimeStatus::Active => "active".to_string(),
                poem_api::fast_mode::FastModeRuntimeStatus::Rejected => "rejected".to_string(),
                poem_api::fast_mode::FastModeRuntimeStatus::Cooldown { remaining, reason } => {
                    format!("cooldown:{reason:?}:{}s", remaining.as_secs())
                }
            };
            Ok([
                "fast: status".to_string(),
                format!("fast_mode={status}"),
                format!("fast_snapshot={current}"),
                format!("runtime_status={runtime_status}"),
                format!("hint={}", t("cli.fast.hintToggle")),
                format!("hint={}", t("cli.fast.hintPremium")),
                format!(
                    "config_source={}",
                    if context.config.contains_key("fast") {
                        "memory"
                    } else if context.runtime_config.project.fast_mode.is_some() {
                        "runtime_config"
                    } else {
                        "default"
                    }
                ),
            ]
            .join("\n"))
        }
    }
}

fn apply_fast_mode_preference(context: &mut CliContext, enable: bool) -> Result<String, CliError> {
    let settings_path = writable_user_settings_path(context).ok_or_else(|| CliError::Config {
        reason: t("cli.fast.requiresWritableSettings"),
    })?;

    if enable {
        if let Some(reason) = fast_mode_unavailable_reason(context) {
            return Err(CliError::Config { reason });
        }
        let output = persist_legacy_bool_field(&settings_path, "fastMode", true)
            .map_err(map_config_error)?;
        let CommandOutput::SetOk { key, value } = output else {
            return Err(CliError::Config {
                reason: t("cli.fast.persistenceUnexpected"),
            });
        };
        context
            .config
            .insert("fast".to_string(), "true".to_string());
        context.runtime_config.project.fast_mode = Some(true);
        context
            .runtime_config
            .project
            .legacy_extra
            .insert("fastMode".to_string(), serde_json::Value::Bool(true));
        poem_api::fast_mode::clear_cooldown();
        let previous_model = context
            .runtime_config
            .project
            .api
            .model
            .clone()
            .unwrap_or_else(|| poem_utils::model_registry::default_model_id().to_string());
        let switched_model = !fast_mode_supported_by_model(&previous_model);
        if switched_model {
            context.runtime_config.project.api.model = Some(FAST_MODE_MODEL_ID.to_string());
            context
                .config
                .insert("model".to_string(), FAST_MODE_MODEL_ID.to_string());
        }
        Ok(format!(
            "Fast mode ON\nconfig_persisted=true\nconfig_path={}\nkey={key}\nvalue={value}\nruntime_availability=available\nserver_entitlement=validated-on-first-request\ncooldown_cleared=true\napp_state_updated=true\nmodel_switch={}\neffective_model={}\npricing_notice=Billed as extra usage at a premium rate; separate rate limits apply",
            settings_path.display(),
            if switched_model {
                "opus-4-6"
            } else {
                "unchanged"
            },
            context
                .runtime_config
                .project
                .api
                .model
                .as_deref()
                .unwrap_or(&previous_model),
        ))
    } else {
        let output = config_reset(&settings_path, "fastMode").map_err(map_config_error)?;
        let CommandOutput::SetOk { key, value } = output else {
            return Err(CliError::Config {
                reason: t("cli.fast.resetUnexpected"),
            });
        };
        context
            .config
            .insert("fast".to_string(), "false".to_string());
        context.runtime_config.project.fast_mode = None;
        context
            .runtime_config
            .project
            .legacy_extra
            .remove("fastMode");
        poem_api::fast_mode::clear_cooldown();
        Ok(format!(
            "Fast mode OFF\nconfig_persisted=true\nconfig_path={}\nkey={key}\nvalue={value}\ncooldown_cleared=true\napp_state_updated=true",
            settings_path.display()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;

    #[test]
    fn fast_no_arg_returns_status_like_ts_fast_mode_picker() {
        let mut context = CliContext::snapshot();
        let output = render_fast(&mut context, None).unwrap();
        assert!(output.contains("fast: status"));
        assert!(output.contains("fast_mode=disabled"));
        assert!(output.contains("hint=Use `/fast on`"));
    }

    #[test]
    fn fast_no_arg_reads_structured_runtime_fast_mode_like_ts() {
        let mut context = CliContext::snapshot();
        context.runtime_config.project.fast_mode = Some(true);
        let output = render_fast(&mut context, None).unwrap();
        assert!(output.contains("fast_mode=enabled"));
    }

    #[test]
    fn fast_on_persists_preference_and_updates_live_model_state() {
        let _guard = crate::test_env::lock();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-fast-on-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = root.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("settings.json"), r#"{"unknown":true}"#).unwrap();
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_dir);
        }
        let mut context = CliContext::snapshot();

        let output = render_fast(&mut context, Some("on")).unwrap();

        assert!(output.contains("Fast mode ON"));
        assert!(output.contains("config_persisted=true"));
        assert!(output.contains("runtime_availability=available"));
        assert!(output.contains("cooldown_cleared=true"));
        assert!(output.contains("app_state_updated=true"));
        assert!(output.contains("model_switch=opus-4-6"));
        assert_eq!(context.config.get("fast"), Some(&"true".to_string()));
        assert_eq!(
            context.runtime_config.project.api.model.as_deref(),
            Some(FAST_MODE_MODEL_ID)
        );
        let persisted: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(config_dir.join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(persisted["fastMode"], true);
        assert_eq!(persisted["unknown"], true);
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn fast_off_removes_ts_user_settings_preference_like_ts_undefined() {
        let _guard = crate::test_env::lock();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-fast-off-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = root.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("settings.json"),
            r#"{"fastMode":true,"unknown":true}"#,
        )
        .unwrap();
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_dir);
        }
        let mut context = CliContext::snapshot();

        let output = render_fast(&mut context, Some("off")).unwrap();

        assert!(output.contains("Fast mode OFF"));
        assert!(output.contains("app_state_updated=true"));
        assert!(output.contains("cooldown_cleared=true"));
        assert_eq!(context.config.get("fast"), Some(&"false".to_string()));
        let persisted: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(config_dir.join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(persisted.get("fastMode"), None);
        assert_eq!(persisted["unknown"], true);
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn fast_toggle_works_with_current_snapshot() {
        let _guard = crate::test_env::lock();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-fast-toggle-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = root.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("settings.json"), r#"{}"#).unwrap();
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_dir);
        }
        let mut context = CliContext::snapshot();
        // 从禁用切换为启用
        let output = render_fast(&mut context, Some("toggle")).unwrap();
        assert!(output.contains("Fast mode ON"));
        assert_eq!(context.config.get("fast"), Some(&"true".to_string()));
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn fast_rejects_invalid_arg() {
        let mut context = CliContext::snapshot();
        assert!(render_fast(&mut context, Some("bad")).is_err());
    }

    #[test]
    fn fast_on_rejects_unsupported_provider_before_persisting() {
        let _guard = crate::test_env::lock();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-fast-provider-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = root.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(config_dir.join("settings.json"), r#"{}"#).unwrap();
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_dir);
        }
        let mut context = CliContext::snapshot();
        context.runtime_config.project.api.provider = Some("bedrock".to_string());

        let error = render_fast(&mut context, Some("on")).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("not supported by provider bedrock")
        );
        let persisted: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(config_dir.join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(persisted.get("fastMode"), None);
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
