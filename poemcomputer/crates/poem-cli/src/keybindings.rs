use crate::{CliContext, CliError};
use poem_config::ResolvedSettingSourceKind;
use poem_i18n::t_with_params;
use poem_keybindings::generate_keybindings_template;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

/// 渲染 keybindings 命令输出。
///
/// 旧 TS `/keybindings` 会在启用自定义快捷键功能时创建用户 keybindings 模板文件，
/// 然后调用编辑器打开它。Rust 迁移阶段只在显式 gate 开启时创建同形
/// keybindings.json 模板；不会伪造编辑器打开或 hot-reload watcher。
pub fn render_keybindings(context: &CliContext) -> Result<String, CliError> {
    if !keybinding_customization_enabled(context) {
        return Err(CliError::Config {
            reason: [
                "keybindings".to_string(),
                "legacy_type=local".to_string(),
                "supports_non_interactive=false".to_string(),
                "legacy_gate=getFeatureValue_CACHED_MAY_BE_STALE('tengu_keybinding_customization_release', false)".to_string(),
                "result=fail-closed".to_string(),
                "reason=keybindings customization is feature-gated in TS; set keybindings.enabled=true or POEM_KEYBINDINGS_CUSTOMIZATION_ENABLED=1 to exercise the Rust template creation data path"
                    .to_string(),
            ]
            .join("\n"),
        });
    }
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }

    let path = keybindings_path(context).ok_or_else(|| CliError::Config {
        reason: poem_i18n::t("cli.keybindings.noConfigHome"),
    })?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.keybindings.createDirFailed",
                &[
                    ("path", &parent.display().to_string()),
                    ("error", &error.to_string()),
                ],
            ),
        })?;
    }
    let mut created = false;
    match OpenOptions::new().write(true).create_new(true).open(&path) {
        Ok(mut file) => {
            let write_result = file
                .write_all(generate_keybindings_template().as_bytes())
                .and_then(|()| file.sync_all());
            if let Err(error) = write_result {
                drop(file);
                let _ = fs::remove_file(&path);
                return Err(CliError::Config {
                    reason: t_with_params(
                        "cli.keybindings.writeTemplateFailed",
                        &[
                            ("path", &path.display().to_string()),
                            ("error", &error.to_string()),
                        ],
                    ),
                });
            }
            created = true;
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => {
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.keybindings.createTemplateFailed",
                    &[
                        ("path", &path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            });
        }
    }

    Ok(format!(
        "keybindings\nlegacy_type=local\nsupports_non_interactive=false\nlegacy_gate=getFeatureValue_CACHED_MAY_BE_STALE('tengu_keybinding_customization_release', false)\ntarget_path={}\ncreate_mode=exclusive-wx\nfile_created={created}\nfile_preexisting={}\ntemplate_schema=https://www.schemastore.org/poem-code-keybindings.json\ntemplate_docs=https://code.poem.com/docs/en/keybindings\ntemplate_filters=NON_REBINDABLE shortcuts omitted\neditor_runtime=editFileInEditor\neditor_opened=false\nwatcher_runtime=initializeKeybindingWatcher/chokidar\nwatcher_started=false\nresult={}",
        path.display(),
        !created,
        if created {
            "created-not-opened"
        } else {
            "preexisting-not-opened"
        }
    ))
}

fn keybinding_customization_enabled(context: &CliContext) -> bool {
    env_truthy("POEM_KEYBINDINGS_CUSTOMIZATION_ENABLED")
        || config_bool(context, "keybindings.enabled")
        || config_bool(context, "keybindingsEnabled")
}

fn env_truthy(key: &str) -> bool {
    std::env::var(key).ok().is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn config_bool(context: &CliContext, key: &str) -> bool {
    context.config.get(key).is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    }) || context
        .runtime_config
        .project
        .legacy_extra
        .get(key)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn keybindings_path(context: &CliContext) -> Option<PathBuf> {
    std::env::var_os("POEM_CONFIG_DIR")
        .or_else(|| std::env::var_os("CLAUDE_CONFIG_DIR"))
        .map(PathBuf::from)
        .or_else(|| {
            context
                .runtime_config
                .settings_sources
                .iter()
                .find(|source| source.source == ResolvedSettingSourceKind::UserSettings)
                .and_then(|source| source.path.as_ref())
                .and_then(|path| path.parent())
                .map(PathBuf::from)
        })
        .map(|dir| dir.join("keybindings.json"))
}

#[cfg(test)]
fn image_paste_key() -> &'static str {
    if cfg!(windows) { "alt+v" } else { "ctrl+v" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CliContext;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn keybindings_fails_closed_when_feature_gate_is_unavailable() {
        let _guard = crate::test_env::lock();
        let context = CliContext::snapshot();
        let error = render_keybindings(&context).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("legacy_type=local"));
        assert!(output.contains("supports_non_interactive=false"));
        assert!(output.contains("tengu_keybinding_customization_release"));
        assert!(output.contains("feature-gated"));
    }

    #[test]
    fn keybindings_creates_template_with_explicit_gate_and_config_home_like_ts_wx() {
        let _guard = crate::test_env::lock();
        let root = temp_root("poem-cli-keybindings-create");
        let config_dir = root.join("config");
        fs::create_dir_all(&config_dir).unwrap();
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_dir);
            std::env::set_var("POEM_KEYBINDINGS_CUSTOMIZATION_ENABLED", "1");
        }
        let context = CliContext::snapshot();
        let output = render_keybindings(&context).unwrap();
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
            std::env::remove_var("POEM_KEYBINDINGS_CUSTOMIZATION_ENABLED");
        }
        assert!(output.contains("file_created=true"));
        assert!(output.contains("editor_opened=false"));
        assert!(output.contains("watcher_started=false"));
        let path = config_dir.join("keybindings.json");
        let content = fs::read_to_string(path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(
            parsed.get("$schema").and_then(serde_json::Value::as_str),
            Some("https://www.schemastore.org/poem-code-keybindings.json")
        );
        assert!(
            parsed
                .get("bindings")
                .and_then(serde_json::Value::as_array)
                .is_some()
        );
        assert!(!content.contains("\"ctrl+c\": \"app:interrupt\""));
        assert!(!content.contains("\"ctrl+d\": \"app:exit\""));
        assert!(!content.contains("\"ctrl+m\""));
        assert!(content.contains(&format!("\"{}\": \"chat:imagePaste\"", image_paste_key())));
        assert!(content.contains("\"MessageActions\""));
        assert!(content.contains("\"ctrl+shift+b\": \"app:toggleBrief\""));
        assert!(content.contains("\"cmd+shift+f\": \"app:globalSearch\""));
        assert!(content.contains("\"cmd+shift+p\": \"app:quickOpen\""));
        assert!(content.contains("\"meta+j\": \"app:toggleTerminal\""));
        assert!(content.contains("\"space\": \"voice:pushToTalk\""));
        if cfg!(windows) {
            assert!(!content.contains("\"ctrl+v\": \"chat:imagePaste\""));
        } else {
            assert!(!content.contains("\"alt+v\": \"chat:imagePaste\""));
        }
    }

    #[test]
    fn keybindings_existing_file_is_not_overwritten_like_ts_wx() {
        let _guard = crate::test_env::lock();
        let root = temp_root("poem-cli-keybindings-existing");
        let config_dir = root.join("config");
        fs::create_dir_all(&config_dir).unwrap();
        let path = config_dir.join("keybindings.json");
        fs::write(&path, "{\"bindings\":[]}\n").unwrap();
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_dir);
            std::env::set_var("POEM_KEYBINDINGS_CUSTOMIZATION_ENABLED", "1");
        }
        let context = CliContext::snapshot();
        let output = render_keybindings(&context).unwrap();
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
            std::env::remove_var("POEM_KEYBINDINGS_CUSTOMIZATION_ENABLED");
        }
        assert!(output.contains("file_created=false"));
        assert!(output.contains("file_preexisting=true"));
        assert_eq!(fs::read_to_string(path).unwrap(), "{\"bindings\":[]}\n");
    }

    #[test]
    fn keybindings_respects_write_policy() {
        let mut context = CliContext::snapshot();
        context.allow_write = false;
        context
            .config
            .insert("keybindings.enabled".to_string(), "true".to_string());

        let error = render_keybindings(&context).unwrap_err();

        assert!(matches!(error, CliError::PermissionDenied));
    }

    fn temp_root(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("{prefix}-{nonce}"))
    }
}
