//! 配置校验。
//!
//! 实现运行配置的结构和语义校验，确保配置适合启动运行时。

use crate::schema::{ConfigError, ProjectConfig, canonicalize_language};
use poem_i18n::t;

/// 校验运行配置。
///
/// `project` 是合并后的配置；返回值表示配置是否适合启动运行时。
/// 该函数不会校验 API key 是否有效，也不会连接网络。
pub fn validate_runtime_config(project: &ProjectConfig) -> Result<(), ConfigError> {
    crate::memos_local_services::MemosLocalServicesSettings::parse(
        project.legacy_extra.get("memoryLocalServices"),
    )
    .map_err(|reason| ConfigError::InvalidField {
        field: "memoryLocalServices".into(),
        reason,
    })?;
    if let Some(value) = project.legacy_extra.get("runtimePreferences") {
        crate::runtime_preferences::validate(value).map_err(|reason| {
            ConfigError::InvalidField {
                field: "runtimePreferences".into(),
                reason,
            }
        })?;
    }

    canonicalize_language(&project.language)?;
    if project.api.format.trim().is_empty() {
        return Err(ConfigError::InvalidField {
            field: "api.format".to_string(),
            reason: t("validation.cannotBeEmpty"),
        });
    }
    if let Some(timeout_ms) = project.api.timeout_ms
        && timeout_ms == 0
    {
        return Err(ConfigError::InvalidField {
            field: "api.timeout".to_string(),
            reason: t("validation.mustBeGreaterThanZero"),
        });
    }
    if let Some(temperature) = project.api.temperature
        && !is_valid_temperature(temperature)
    {
        return Err(ConfigError::InvalidField {
            field: "api.temperature".to_string(),
            reason: t("validation.temperatureRange"),
        });
    }
    if let Some(top_p) = project.api.top_p
        && !is_valid_top_p(top_p)
    {
        return Err(ConfigError::InvalidField {
            field: "api.top_p".to_string(),
            reason: t("validation.topPRange"),
        });
    }
    if !is_valid_diff_tool(&project.diff_tool) {
        return Err(ConfigError::InvalidField {
            field: "diffTool".to_string(),
            reason: t("validation.diffToolValues"),
        });
    }
    if !is_valid_permission_mode(&project.permission_mode) {
        return Err(ConfigError::InvalidField {
            field: "permissionMode".to_string(),
            reason: t("validation.permissionModeValues"),
        });
    }
    if !is_valid_optional_disable_flag(&project.permissions.disable_bypass_permissions_mode) {
        return Err(ConfigError::InvalidField {
            field: "permissions.disableBypassPermissionsMode".to_string(),
            reason: t("validation.mustBeDisable"),
        });
    }
    if !is_valid_optional_disable_flag(&project.permissions.disable_auto_mode) {
        return Err(ConfigError::InvalidField {
            field: "permissions.disableAutoMode".to_string(),
            reason: t("validation.mustBeDisable"),
        });
    }
    if !is_valid_optional_disable_flag(&project.disable_auto_mode) {
        return Err(ConfigError::InvalidField {
            field: "disableAutoMode".to_string(),
            reason: t("validation.mustBeDisable"),
        });
    }
    if let Some(output_format) = project.session.output_format.as_deref()
        && !is_valid_output_format(output_format)
    {
        return Err(ConfigError::InvalidField {
            field: "session.outputFormat".to_string(),
            reason: t("validation.outputFormatValues"),
        });
    }
    if let Some(input_format) = project.session.input_format.as_deref()
        && !is_valid_input_format(input_format)
    {
        return Err(ConfigError::InvalidField {
            field: "session.inputFormat".to_string(),
            reason: t("validation.inputFormatValues"),
        });
    }
    Ok(())
}

/// 校验采样温度范围。
///
/// `temperature` 是采样温度；返回值表示是否在合法范围内。
pub fn is_valid_temperature(temperature: f64) -> bool {
    (0.0..=2.0).contains(&temperature)
}

/// 校验 top-p 范围。
///
/// `top_p` 是 top-p 参数；返回值表示是否在合法范围内。
pub fn is_valid_top_p(top_p: f64) -> bool {
    (0.0..=1.0).contains(&top_p)
}

/// 校验权限模式。
///
/// `mode` 是权限模式字符串；返回值表示是否为合法值。
///
/// 比较时忽略大小写：运行时（`permission_presets::is_full_access_mode`）会把
/// `bypass`/`allow`/`allowAll`/`allow-all` 视为 full-access 别名，配置校验必须
/// 与之一致，否则合法别名会被判为非法配置。
pub fn is_valid_permission_mode(mode: &str) -> bool {
    poem_protocol::canonical_permission_mode(mode).is_some_and(|mode| mode != "bubble")
}

/// 校验 UI 模式。
///
/// `mode` 是 UI 模式字符串；返回值表示是否为合法值。
pub fn is_valid_ui_mode(mode: &str) -> bool {
    matches!(mode, "tui" | "web")
}

/// 校验差异展示工具。
///
/// `tool` 是旧全局配置 `diffTool` 字符串；返回值表示是否为合法值。
pub fn is_valid_diff_tool(tool: &str) -> bool {
    matches!(tool, "auto" | "terminal")
}

/// 校验非交互输出格式。
///
/// `format` 对齐 TS root commander `--output-format` 的 choices。
pub fn is_valid_output_format(format: &str) -> bool {
    matches!(format, "text" | "json" | "stream-json")
}

/// 校验非交互输入格式。
///
/// `format` 对齐 TS root commander `--input-format` 的 choices。
pub fn is_valid_input_format(format: &str) -> bool {
    matches!(format, "text" | "stream-json")
}

fn is_valid_optional_disable_flag(value: &Option<String>) -> bool {
    value.as_deref().is_none_or(|value| value == "disable")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ApiConfig, ProjectConfig};

    #[test]
    fn permission_modes_match_ts_and_legacy_runtime_values() {
        for mode in [
            "default",
            "plan",
            "acceptEdits",
            "bypassPermissions",
            "dontAsk",
            "auto",
            "ask",
            "yolo",
        ] {
            assert!(is_valid_permission_mode(mode), "{mode}");
            let mut config = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
            config.permission_mode = mode.to_string();
            validate_runtime_config(&config).unwrap();
        }
    }

    #[test]
    fn invalid_permission_mode_is_rejected_by_runtime_validation() {
        let mut config = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        config.permission_mode = "invalid".to_string();
        let error = validate_runtime_config(&config).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, .. } if field == "permissionMode"
        ));
    }

    #[test]
    fn invalid_permission_disable_flags_are_rejected() {
        let mut config = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        config.permissions.disable_bypass_permissions_mode = Some("false".to_string());
        let error = validate_runtime_config(&config).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, .. }
                if field == "permissions.disableBypassPermissionsMode"
        ));

        let mut config = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        config.disable_auto_mode = Some("false".to_string());
        let error = validate_runtime_config(&config).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, .. } if field == "disableAutoMode"
        ));
    }

    #[test]
    fn disable_flags_do_not_reject_disabled_default_modes_like_ts_startup() {
        let mut bypass = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        bypass.permission_mode = "bypassPermissions".to_string();
        bypass.permissions.disable_bypass_permissions_mode = Some("disable".to_string());
        validate_runtime_config(&bypass).unwrap();

        let mut auto = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        auto.permission_mode = "auto".to_string();
        auto.permissions.disable_auto_mode = Some("disable".to_string());
        validate_runtime_config(&auto).unwrap();
    }

    #[test]
    fn session_formats_match_ts_root_commander_choices() {
        for format in ["text", "json", "stream-json"] {
            assert!(is_valid_output_format(format));
        }
        for format in ["text", "stream-json"] {
            assert!(is_valid_input_format(format));
        }
        assert!(!is_valid_output_format("yaml"));
        assert!(!is_valid_input_format("json"));
    }

    #[test]
    fn invalid_session_format_is_rejected() {
        let mut config = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        config.session.output_format = Some("yaml".to_string());
        let error = validate_runtime_config(&config).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, .. } if field == "session.outputFormat"
        ));
    }

    #[test]
    fn invalid_sampling_values_are_rejected() {
        let mut temperature = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        temperature.api.temperature = Some(2.1);
        let error = validate_runtime_config(&temperature).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, .. } if field == "api.temperature"
        ));

        let mut top_p = ProjectConfig::new("zh", ApiConfig::new("auto").unwrap()).unwrap();
        top_p.api.top_p = Some(-0.01);
        let error = validate_runtime_config(&top_p).unwrap_err();
        assert!(matches!(
            error,
            ConfigError::InvalidField { field, .. } if field == "api.top_p"
        ));
    }
}
