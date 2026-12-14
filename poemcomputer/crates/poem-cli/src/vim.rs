use crate::{CliContext, CliError};
use poem_config::ResolvedSettingSourceKind;
use poem_config::commands::persist_legacy_string_field;
use poem_i18n::{t, t_with_params};
use std::path::PathBuf;

/// 渲染 vim 命令输出。
///
/// 旧 TS `/vim` 会读取并保存全局配置 `editorMode`：
/// `emacs` 兼容为 `normal`，然后在 `normal` 和 `vim` 之间切换。
pub fn render_vim(context: &mut CliContext, toggle: Option<&str>) -> Result<String, CliError> {
    let current = current_editor_mode(context);
    let requested = toggle.map(str::trim).filter(|value| !value.is_empty());
    let new_mode = match requested {
        Some("on") => "vim",
        Some("off") => "normal",
        Some("toggle") | None => {
            if current == "normal" {
                "vim"
            } else {
                "normal"
            }
        }
        Some(value) => {
            return Err(CliError::Config {
                reason: t_with_params("vim.unsupportedArg", &[("value", value)]),
            });
        }
    };

    let settings_path = writable_user_settings_path(context).ok_or_else(|| CliError::Config {
        reason: t("cli.vim.requiresWritableSettingsPath"),
    })?;
    persist_legacy_string_field(&settings_path, "editorMode", new_mode).map_err(|error| {
        CliError::Config {
            reason: error.to_string(),
        }
    })?;
    context.runtime_config.project.editor_mode = Some(new_mode.to_string());
    context
        .config
        .insert("editorMode".to_string(), new_mode.to_string());

    Ok(format!(
        "Editor mode set to {new_mode}.\n{}\nconfig_persisted=true\nconfig_path={}",
        editor_mode_hint(new_mode),
        settings_path.display()
    ))
}

pub fn render_vim_status(context: &CliContext) -> Result<String, CliError> {
    let current = current_editor_mode(context);
    Ok(format!(
        "Editor mode is {current}.\n{}",
        editor_mode_hint(&current)
    ))
}

fn current_editor_mode(context: &CliContext) -> String {
    let current = context
        .runtime_config
        .project
        .editor_mode
        .as_deref()
        .or_else(|| context.config.get("editorMode").map(String::as_str))
        .or_else(|| context.config.get("vim").map(String::as_str))
        .unwrap_or("normal");
    match current {
        "vim" | "true" => "vim".to_string(),
        "normal" | "emacs" | "false" => "normal".to_string(),
        _ => "normal".to_string(),
    }
}

fn editor_mode_hint(mode: &str) -> &'static str {
    match mode {
        "vim" => "Vim keybindings are enabled.",
        _ => "Normal keybindings are enabled.",
    }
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
    use crate::CliContext;
    use poem_config::{
        ProjectConfig, ResolvedConfig, ResolvedSettingSourceKind, ResolvedSettingsSource,
    };

    #[test]
    fn vim_status_reports_normalized_mode() {
        let context = CliContext::snapshot();
        let output = render_vim_status(&context).unwrap();
        assert!(output.contains("Editor mode is normal"));
    }

    #[test]
    fn vim_status_reads_structured_runtime_editor_mode_like_ts() {
        let mut context = CliContext::snapshot();
        context.runtime_config.project.editor_mode = Some("vim".to_string());
        context
            .config
            .insert("editorMode".to_string(), "normal".to_string());

        let output = render_vim_status(&context).unwrap();

        assert!(output.contains("Editor mode is vim"));
        assert!(!output.contains("normal"));
    }

    #[test]
    fn vim_toggle_persists_editor_mode_like_ts() {
        let dir = temp_dir("poem-cli-vim-toggle");
        let settings_path = dir.join("settings.json");
        std::fs::write(
            &settings_path,
            r#"{"language":"zh","api":{"format":"auto"},"editorMode":"emacs","unknown":{"keep":true}}"#,
        )
        .unwrap();
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("editorMode".to_string(), "emacs".to_string());
        context.runtime_config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(settings_path.clone()),
            )],
        );

        let output = render_vim(&mut context, Some("toggle")).unwrap();

        assert!(output.contains("Editor mode set to vim"));
        assert_eq!(
            context.config.get("editorMode").map(String::as_str),
            Some("vim")
        );
        assert_eq!(
            context.runtime_config.project.editor_mode.as_deref(),
            Some("vim")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["editorMode"], "vim");
        assert_eq!(persisted["unknown"]["keep"], true);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn vim_off_persists_normal_mode_like_ts() {
        let dir = temp_dir("poem-cli-vim-off");
        let settings_path = dir.join("settings.json");
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("editorMode".to_string(), "vim".to_string());
        context.runtime_config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::UserSettings,
                ProjectConfig::default(),
                Some(settings_path.clone()),
            )],
        );

        let output = render_vim(&mut context, Some("off")).unwrap();

        assert!(output.contains("Editor mode set to normal"));
        assert_eq!(
            context.runtime_config.project.editor_mode.as_deref(),
            Some("normal")
        );
        let persisted: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&settings_path).unwrap()).unwrap();
        assert_eq!(persisted["editorMode"], "normal");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn vim_rejects_invalid_arg() {
        let mut context = CliContext::snapshot();
        assert!(render_vim(&mut context, Some("bad")).is_err());
    }

    #[test]
    fn vim_toggle_does_not_mutate_memory_without_persistence() {
        let _env = crate::test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
        }
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("editorMode".to_string(), "normal".to_string());

        let error = render_vim(&mut context, Some("toggle")).unwrap_err();

        assert!(error.to_string().contains("writable TS user settings path"));
        assert_eq!(
            context.config.get("editorMode").map(String::as_str),
            Some("normal")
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
}
