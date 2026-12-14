//! 沙箱模式命令。

use crate::{CliContext, CliError};
use poem_config::{ConfigError, ResolvedSettingSourceKind};
use poem_i18n::{t, t_with_params};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SandboxRuntimeStatus {
    pub enabled: bool,
    pub selected_backend: Option<String>,
    pub available_backends: Vec<String>,
    pub settings_locked: bool,
    pub excluded_commands: Vec<String>,
}

/// 渲染沙箱模式命令输出。
///
/// 旧 TS `/sandbox` 通过 SandboxManager 做平台、依赖、策略锁检查；Rust CLI
/// 使用与 ShellExecutor 相同的配置解析和后端预检，避免展示状态与执行数据面分叉。
pub fn render_sandbox_toggle(
    context: &mut CliContext,
    toggle: Option<&str>,
) -> Result<String, CliError> {
    let arg = toggle.map(str::trim).filter(|value| !value.is_empty());
    match arg {
        None | Some("status") => {
            let status = sandbox_runtime_status(context)?;

            Ok([
                "sandbox: status".to_string(),
                format!("enabled={}", status.enabled),
                format!("settings_locked={}", status.settings_locked),
                format!("excluded_commands_count={}", status.excluded_commands.len()),
                format!(
                    "excluded_commands={}",
                    if status.excluded_commands.is_empty() {
                        "<none>".to_string()
                    } else {
                        status.excluded_commands.join(", ")
                    }
                ),
                format!(
                    "selected_backend={}",
                    status.selected_backend.as_deref().unwrap_or("unavailable")
                ),
                format!(
                    "available_backends={}",
                    if status.available_backends.is_empty() {
                        "<none>".to_string()
                    } else {
                        status.available_backends.join(", ")
                    }
                ),
                format!("hint={}", t("cli.sandboxToggle.excludeHint")),
                "SandboxManager_runtime=initialized".to_string(),
            ]
            .join("\n"))
        }
        Some(value)
            if value == "on"
                || value == "off"
                || value == "true"
                || value == "false"
                || value == "1"
                || value == "0" =>
        {
            let enabled = matches!(value, "on" | "true" | "1");
            set_sandbox_enabled(context, enabled)?;
            let status = sandbox_runtime_status(context)?;
            Ok(format!(
                "sandbox: {}\nconfig_persisted=true\nselected_backend={}\nSandboxManager_runtime=initialized",
                if enabled { "enabled" } else { "disabled" },
                status.selected_backend.as_deref().unwrap_or("unavailable")
            ))
        }
        Some(value) if value == "exclude" || value.starts_with("exclude ") => {
            let pattern = value
                .strip_prefix("exclude")
                .unwrap_or_default()
                .trim()
                .trim_matches(['"', '\'']);
            if pattern.is_empty() {
                return Err(CliError::Config {
                    reason: "Error: Please provide a command pattern to exclude (e.g., /sandbox exclude \"npm run test:*\")".to_string(),
                });
            }
            add_sandbox_excluded_command(context, pattern)
        }
        Some(value) => Err(CliError::Config {
            reason: format!("Error: Unknown subcommand \"{value}\". Available subcommand: exclude"),
        }),
    }
}

fn add_sandbox_excluded_command(
    context: &mut CliContext,
    pattern: &str,
) -> Result<String, CliError> {
    if sandbox_settings_locked_by_higher_priority_source(context) {
        return Err(CliError::Config {
            reason: t("cli.sandboxToggle.errorOverridden"),
        });
    }
    let path = writable_local_settings_path(context).ok_or_else(|| CliError::Config {
        reason: t_with_params(
            "cli.sandboxToggle.excludeNeedsLocalSettings",
            &[("pattern", pattern)],
        ),
    })?;
    let added =
        persist_sandbox_excluded_command(&path, pattern).map_err(|reason| CliError::Config {
            reason: t_with_params(
                "cli.sandboxToggle.excludeUpdateFailed",
                &[("reason", reason.as_str())],
            ),
        })?;
    sync_local_sandbox_excluded_command(context, pattern);
    Ok(format!(
        "Added \"{pattern}\" to excluded commands in {}\nconfig_persisted=true\npattern={pattern}\nadded={added}\nSandboxManager_runtime=initialized",
        relative_to_workspace(&path, &context.workspace_root)
    ))
}

pub(crate) fn sandbox_runtime_status(
    context: &CliContext,
) -> Result<SandboxRuntimeStatus, CliError> {
    let options = poem_shell::SandboxExecutionOptions::from_resolved_settings(
        context.runtime_config.project.sandbox.as_ref(),
        &context.workspace_root,
    )
    .map_err(|reason| CliError::Config { reason })?;
    let manager = poem_shell::SandboxManager::new();
    let selected_backend = manager
        .best_backend_for_policy(&options.policy)
        .map(|backend| backend.backend_type().as_str().to_string());
    let available_backends = manager
        .backend_summary()
        .into_iter()
        .filter(|backend| backend.available)
        .map(|backend| backend.backend.as_str().to_string())
        .collect();
    Ok(SandboxRuntimeStatus {
        enabled: options.enabled,
        selected_backend,
        available_backends,
        settings_locked: sandbox_settings_locked_by_higher_priority_source(context),
        excluded_commands: options.excluded_commands,
    })
}

pub(crate) fn set_sandbox_enabled(context: &mut CliContext, enabled: bool) -> Result<(), CliError> {
    if sandbox_settings_locked_by_higher_priority_source(context) {
        return Err(CliError::Config {
            reason: t("cli.sandboxToggle.overridden"),
        });
    }
    let path = writable_local_settings_path(context).ok_or_else(|| CliError::Config {
        reason: t("cli.sandboxToggle.toggleNeedsPath"),
    })?;
    poem_config::commands::mutate_json_config_atomic(&path, |root| {
        let sandbox = sandbox_object_mut(root)?;
        sandbox.insert("enabled".to_string(), Value::Bool(enabled));
        Ok(())
    })
    .map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.sandboxToggle.toggleUpdateFailed",
            &[("error", error.to_string().as_str())],
        ),
    })?;
    sync_sandbox_enabled(context, enabled);
    Ok(())
}

fn writable_local_settings_path(context: &CliContext) -> Option<PathBuf> {
    context
        .runtime_config
        .settings_sources
        .iter()
        .find(|source| source.source == ResolvedSettingSourceKind::LocalSettings)
        .and_then(|source| source.path.clone())
        .or_else(|| {
            Some(
                context
                    .workspace_root
                    .join(".poem")
                    .join("settings.local.json"),
            )
        })
}

fn sandbox_settings_locked_by_higher_priority_source(context: &CliContext) -> bool {
    context
        .runtime_config
        .settings_sources
        .iter()
        .any(|source| {
            matches!(
                source.source,
                ResolvedSettingSourceKind::FlagSettings | ResolvedSettingSourceKind::PolicySettings
            ) && source
                .config
                .sandbox
                .as_ref()
                .and_then(Value::as_object)
                .is_some_and(|sandbox| {
                    sandbox.contains_key("enabled")
                        || sandbox.contains_key("autoAllowBashIfSandboxed")
                        || sandbox.contains_key("allowUnsandboxedCommands")
                })
        })
}

fn persist_sandbox_excluded_command(path: &Path, pattern: &str) -> Result<bool, String> {
    let mut added = false;
    poem_config::commands::mutate_json_config_atomic(path, |root| {
        let sandbox = sandbox_object_mut(root)?;
        let excluded = sandbox
            .entry("excludedCommands".to_string())
            .or_insert_with(|| Value::Array(Vec::new()));
        let excluded_commands =
            excluded
                .as_array_mut()
                .ok_or_else(|| ConfigError::InvalidField {
                    field: "sandbox.excludedCommands".to_string(),
                    reason: t("cli.sandboxToggle.mustBeArray"),
                })?;
        if !excluded_commands
            .iter()
            .any(|value| value.as_str() == Some(pattern))
        {
            excluded_commands.push(Value::String(pattern.to_string()));
            added = true;
        }
        Ok(())
    })
    .map_err(|error| error.to_string())?;
    Ok(added)
}

fn sandbox_object_mut(
    root: &mut Map<String, Value>,
) -> Result<&mut Map<String, Value>, ConfigError> {
    root.entry("sandbox".to_string())
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| ConfigError::InvalidField {
            field: "sandbox".to_string(),
            reason: t("cli.sandboxToggle.mustBeObject"),
        })
}

fn sync_local_sandbox_excluded_command(context: &mut CliContext, pattern: &str) {
    add_excluded_command_to_value(&mut context.runtime_config.project.sandbox, pattern);
    if let Some(source) = context
        .runtime_config
        .settings_sources
        .iter_mut()
        .find(|source| source.source == ResolvedSettingSourceKind::LocalSettings)
    {
        add_excluded_command_to_value(&mut source.config.sandbox, pattern);
    }
}

fn add_excluded_command_to_value(sandbox: &mut Option<Value>, pattern: &str) {
    let object = sandbox
        .get_or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut();
    let Some(object) = object else { return };
    let items = object
        .entry("excludedCommands".to_string())
        .or_insert_with(|| Value::Array(Vec::new()))
        .as_array_mut();
    if let Some(items) = items
        && !items.iter().any(|value| value.as_str() == Some(pattern))
    {
        items.push(Value::String(pattern.to_string()));
    }
}

fn sync_sandbox_enabled(context: &mut CliContext, enabled: bool) {
    set_sandbox_enabled_in_value(&mut context.runtime_config.project.sandbox, enabled);
    if let Some(source) = context
        .runtime_config
        .settings_sources
        .iter_mut()
        .find(|source| source.source == ResolvedSettingSourceKind::LocalSettings)
    {
        set_sandbox_enabled_in_value(&mut source.config.sandbox, enabled);
    }
}

fn set_sandbox_enabled_in_value(sandbox: &mut Option<Value>, enabled: bool) {
    let object = sandbox
        .get_or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut();
    if let Some(object) = object {
        object.insert("enabled".to_string(), Value::Bool(enabled));
    }
}

fn relative_to_workspace(path: &Path, workspace_root: &Path) -> String {
    path.strip_prefix(workspace_root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::{ProjectConfig, ResolvedConfig, ResolvedSettingsSource};

    #[test]
    fn sandbox_status_returns_read_only_summary() {
        let context = CliContext::snapshot();
        let mut context = context;
        let output = render_sandbox_toggle(&mut context, None).unwrap();
        assert!(output.contains("sandbox: status"));
        assert!(output.contains("enabled="));
        assert!(output.contains("selected_backend="));
        assert!(output.contains("SandboxManager_runtime=initialized"));
        assert!(output.contains("excluded_commands_count="));
    }

    #[test]
    fn sandbox_toggle_persists_and_updates_current_runtime() {
        let root =
            std::env::temp_dir().join(format!("poem-cli-sandbox-toggle-{}", uuid::Uuid::new_v4()));
        let path = root.join(".poem").join("settings.local.json");
        let mut context = context_with_local_settings(&root, &path);

        let output = render_sandbox_toggle(&mut context, Some("off")).unwrap();

        assert!(output.contains("sandbox: disabled"));
        let persisted: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(persisted["sandbox"]["enabled"], false);
        assert_eq!(
            context.runtime_config.project.sandbox.as_ref().unwrap()["enabled"],
            false
        );
        let local = context
            .runtime_config
            .settings_sources
            .iter()
            .find(|source| source.source == ResolvedSettingSourceKind::LocalSettings)
            .unwrap();
        assert_eq!(local.config.sandbox.as_ref().unwrap()["enabled"], false);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sandbox_exclude_creates_default_local_settings_like_ts() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-sandbox-default-local-{}",
            std::process::id()
        ));
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        let output =
            render_sandbox_toggle(&mut context, Some("exclude \"npm run test:*\"")).unwrap();
        assert!(output.contains(".poem/settings.local.json"));
        let path = root.join(".poem").join("settings.local.json");
        let persisted: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            persisted["sandbox"]["excludedCommands"],
            serde_json::json!(["npm run test:*"])
        );
        assert!(!context.config.contains_key("allow_write"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sandbox_rejects_invalid() {
        let mut context = CliContext::snapshot();
        assert!(render_sandbox_toggle(&mut context, Some("invalid")).is_err());
    }

    #[test]
    fn sandbox_exclude_persists_local_settings_like_ts() {
        let root =
            std::env::temp_dir().join(format!("poem-cli-sandbox-exclude-{}", std::process::id()));
        let path = root.join(".poem").join("settings.local.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"sandbox":{"enabled":true,"excludedCommands":["cargo test"]},"keep":true}"#,
        )
        .unwrap();
        let mut context = context_with_local_settings(&root, &path);

        let output =
            render_sandbox_toggle(&mut context, Some("exclude \"npm run test:*\"")).unwrap();

        assert!(output.contains("Added \"npm run test:*\" to excluded commands"));
        assert!(output.contains("config_persisted=true"));
        assert!(output.contains("SandboxManager_runtime=initialized"));
        let persisted: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(persisted["keep"], true);
        assert_eq!(persisted["sandbox"]["enabled"], true);
        assert_eq!(
            persisted["sandbox"]["excludedCommands"],
            serde_json::json!(["cargo test", "npm run test:*"])
        );
        let local_source = context
            .runtime_config
            .settings_sources
            .iter()
            .find(|source| source.source == ResolvedSettingSourceKind::LocalSettings)
            .unwrap();
        assert_eq!(
            local_source.config.sandbox.as_ref().unwrap()["excludedCommands"],
            serde_json::json!(["npm run test:*"])
        );
        assert_eq!(
            context.runtime_config.project.sandbox.as_ref().unwrap()["excludedCommands"],
            serde_json::json!(["npm run test:*"])
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sandbox_exclude_is_idempotent() {
        let root = std::env::temp_dir().join(format!(
            "poem-cli-sandbox-exclude-idempotent-{}",
            std::process::id()
        ));
        let path = root.join(".poem").join("settings.local.json");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"sandbox":{"excludedCommands":["npm run test:*"]}}"#,
        )
        .unwrap();
        let mut context = context_with_local_settings(&root, &path);

        let output =
            render_sandbox_toggle(&mut context, Some("exclude \"npm run test:*\"")).unwrap();

        assert!(output.contains("added=false"));
        let persisted: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            persisted["sandbox"]["excludedCommands"],
            serde_json::json!(["npm run test:*"])
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn sandbox_exclude_respects_policy_lock_like_ts() {
        let root =
            std::env::temp_dir().join(format!("poem-cli-sandbox-policy-{}", std::process::id()));
        let path = root.join(".poem").join("settings.local.json");
        let mut context = context_with_local_settings(&root, &path);
        let mut policy = ProjectConfig::default();
        policy.sandbox = Some(serde_json::json!({"enabled": true}));
        context
            .runtime_config
            .settings_sources
            .push(ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::PolicySettings,
                policy,
                None,
            ));

        let error =
            render_sandbox_toggle(&mut context, Some("exclude \"npm run test:*\"")).unwrap_err();

        assert!(error.to_string().contains("higher-priority configuration"));
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(root);
    }

    fn context_with_local_settings(root: &Path, path: &Path) -> CliContext {
        let mut config = ProjectConfig::default();
        config.sandbox = Some(serde_json::json!({"excludedCommands": []}));
        let runtime_config = ResolvedConfig::new_with_sources(
            ProjectConfig::default(),
            vec![path.to_path_buf()],
            vec![ResolvedSettingsSource::new(
                ResolvedSettingSourceKind::LocalSettings,
                config,
                Some(path.to_path_buf()),
            )],
        );
        CliContext::from_runtime_config(runtime_config).with_workspace_root(root.to_path_buf())
    }
}
