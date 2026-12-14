//! 主题管理模块。
//!
//! 覆盖主题查看、切换和列表。

use crate::settings_path::{map_config_error, writable_user_settings_path};
use crate::{CliContext, CliError};
use poem_config::commands::{CommandOutput, persist_legacy_theme_field};
use poem_i18n::t;

/// 渲染 theme 命令输出。
///
/// 对齐 TS ThemePicker：无参数时返回当前主题状态和可选列表，有参数时持久化主题设置。
pub fn render_theme(context: &mut CliContext, name: Option<&str>) -> Result<String, CliError> {
    let current = context
        .runtime_config
        .project
        .theme
        .clone()
        .or_else(|| context.config.get("theme").cloned())
        .unwrap_or_else(|| "runtime-default".to_string());
    match name.map(str::trim).filter(|value| !value.is_empty()) {
        Some(theme_name) => {
            let settings_path =
                writable_user_settings_path(context).ok_or_else(|| CliError::Config {
                    reason: t("theme.setNeedsWritablePath"),
                })?;
            let output =
                persist_legacy_theme_field(&settings_path, theme_name).map_err(map_config_error)?;
            let CommandOutput::SetOk { key, value } = output else {
                return Err(CliError::Config {
                    reason: t("theme.setUnexpectedResult"),
                });
            };
            let reload_warning =
                crate::settings_path::reload_context_after_settings_commit(context).err();
            let effective = context
                .runtime_config
                .project
                .theme
                .as_deref()
                .unwrap_or("runtime-default");
            Ok(format!(
                "theme: set ok\ntheme={theme_name}\nconfig_persisted=true\nconfig_path={}\nkey={key}\nvalue={value}\neffective_theme={}\nruntime_reload_warning={}",
                settings_path.display(),
                if reload_warning.is_some() {
                    "unknown"
                } else {
                    effective
                },
                reload_warning
                    .map(|error| error.to_string())
                    .unwrap_or_default()
            ))
        }
        None => {
            // 对齐 TS ThemePicker：无参数时返回当前主题和可用列表
            let available_themes = available_theme_names();
            Ok([
                "theme: status".to_string(),
                format!("current_theme={current}"),
                format!("available_themes={}", available_themes.join(", ")),
                format!("hint={}", t("cli.theme.hint")),
            ]
            .join("\n"))
        }
    }
}

/// 返回可用主题列表，对齐 TS ThemePicker。
fn available_theme_names() -> Vec<&'static str> {
    vec!["light", "dark", "ansi", "auto"]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_no_arg_returns_status_like_ts_picker() {
        let mut context = CliContext::snapshot();
        let output = render_theme(&mut context, None).unwrap();
        assert!(output.contains("theme: status"));
        assert!(output.contains("current_theme="));
        assert!(output.contains("available_themes="));
    }

    #[test]
    fn theme_no_arg_reads_structured_runtime_theme_like_ts_settings() {
        let mut context = CliContext::snapshot();
        context.runtime_config.project.theme = Some("light".to_string());

        let output = render_theme(&mut context, None).unwrap();

        assert!(output.contains("current_theme=light"));
    }

    #[test]
    fn theme_selection_persists_global_theme() {
        let _guard = crate::test_env::lock();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-theme-set-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = root.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("settings.json"),
            r#"{"theme":"dark","unknown":{"keep":true}}"#,
        )
        .unwrap();
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_dir);
        }
        let mut context = CliContext::snapshot();

        let output = render_theme(&mut context, Some("light-daltonized")).unwrap();

        assert!(output.contains("theme: set ok"));
        assert!(output.contains("config_persisted=true"));
        assert_eq!(
            context.config.get("theme"),
            Some(&"light-daltonized".to_string())
        );
        assert_eq!(
            context.runtime_config.project.theme.as_deref(),
            Some("light-daltonized")
        );
        let persisted: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(config_dir.join("settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(persisted["theme"], "light-daltonized");
        assert_eq!(persisted["unknown"]["keep"], true);
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn theme_selection_rejects_unknown_theme() {
        let _guard = crate::test_env::lock();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-theme-invalid-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = root.join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_dir);
        }
        let mut context = CliContext::snapshot();

        let error = render_theme(&mut context, Some("blue")).unwrap_err();

        assert!(matches!(error, CliError::Config { .. }));
        assert_eq!(context.config.get("theme"), None);
        assert_eq!(context.runtime_config.project.theme, None);
        assert!(!config_dir.join("settings.json").exists());
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let _ = std::fs::remove_dir_all(root);
    }
}
