//! 计划模式命令。

use crate::editor::open_in_editor;
use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_protocol::SessionId;
use std::fs;

const CURRENT_SESSION_ID_KEYS: &[&str] = &["currentSessionId", "current_session_id", "sessionId"];

/// 渲染顶层 CLI 计划模式命令输出。
///
/// 旧版 `/plan` 是 LocalJSX/AppState session 命令：它调用
/// `handlePlanModeTransition`、`setAppState`、`applyPermissionUpdate`，并在已有
/// plan 模式时读取当前会话的 plan 文件或打开编辑器。非交互顶层 CLI 没有这套
/// AppState runtime，不能只修改 `context.config` 内存快照后报告 "Enabled plan mode"。
pub fn render_plan(context: &mut CliContext, toggle: Option<&str>) -> Result<String, CliError> {
    if !context.allow_write {
        return Err(CliError::PermissionDenied);
    }
    let arg = toggle.unwrap_or_default().trim();
    if matches!(arg, "off" | "false" | "0" | "disable" | "disabled") {
        return crate::config::set_config_with_source(
            context,
            "permissionMode".into(),
            "ask".into(),
            Some("local"),
        );
    }
    if !context.config.contains_key("currentSessionId") {
        context
            .config
            .insert("currentSessionId".into(), uuid::Uuid::new_v4().to_string());
    }
    if !is_plan_mode(context) {
        crate::config::set_config_with_source(
            context,
            "permissionMode".into(),
            "plan".into(),
            Some("local"),
        )?;
        if arg.is_empty() {
            return Ok("Enabled plan mode\npermission_mode=plan".into());
        }
    }
    if !arg.is_empty() && !matches!(arg, "open" | "on" | "true" | "1" | "enable" | "enabled") {
        return crate::runtime::run_restricted_prompt_command(context, arg, None, &[]);
    }
    render_plan_for_tui(context, toggle)
}

/// Reapply a session command overlay only while its persisted baseline is unchanged.
pub fn refresh_session_permission_mode(existing: &CliContext, fresh: &mut CliContext) {
    // Session commands survive reloads only while the persisted mode
    // they were based on remains unchanged. Settings edits still win.
    let baseline = existing
        .config
        .get("planPermissionBaseline")
        .map(String::as_str)
        .unwrap_or("ask");
    if fresh.runtime_config.permission_mode == baseline {
        let mode = existing.config.get("sessionPermissionMode").or_else(|| {
            existing
                .config
                .get("permissionMode")
                .filter(|mode| mode.as_str() == "plan")
        });
        if let Some(mode) = mode {
            fresh.config.insert("permissionMode".into(), mode.clone());
            fresh.config.insert("permission_mode".into(), mode.clone());
            fresh.runtime_config.permission_mode = mode.clone();
            fresh.runtime_config.project.permission_mode = mode.clone();
            for key in [
                "sessionPermissionMode",
                "planPermissionBaseline",
                "planPreviousPermissionMode",
            ] {
                if let Some(value) = existing.config.get(key) {
                    fresh.config.insert(key.into(), value.clone());
                }
            }
        }
    } else {
        fresh.config.remove("permissionMode");
        fresh.config.remove("permission_mode");
    }
}

/// 渲染 TUI host 内的 `/plan`。
///
/// 该入口只供 Rust TUI 调用。TUI 持有 session-scoped runtime 状态，因此可以复刻旧版
/// AppState 中的会话级 permission mode 切换；顶层 CLI 必须走 fail-closed 边界。
pub fn render_plan_for_tui(
    context: &mut CliContext,
    toggle: Option<&str>,
) -> Result<String, CliError> {
    let arg = toggle.unwrap_or_default().trim();
    if matches!(arg, "off" | "false" | "0" | "disable" | "disabled") {
        let previous = context
            .config
            .remove("planPreviousPermissionMode")
            .unwrap_or_else(|| {
                if is_plan_mode(context) {
                    "ask".into()
                } else {
                    context.runtime_config.permission_mode.clone()
                }
            });
        context
            .config
            .entry("planPermissionBaseline".into())
            .or_insert_with(|| context.runtime_config.permission_mode.clone());
        context
            .config
            .insert("sessionPermissionMode".into(), previous.clone());
        context.runtime_config.permission_mode = previous.clone();
        context.runtime_config.project.permission_mode = previous.clone();
        context
            .config
            .insert("permissionMode".into(), previous.clone());
        context
            .config
            .insert("permission_mode".into(), previous.clone());
        return Ok(format!("Disabled plan mode\npermission_mode={previous}"));
    }
    let enabled = !is_plan_mode(context);
    if enabled {
        let previous = context.runtime_config.permission_mode.clone();
        context
            .config
            .insert("planPreviousPermissionMode".into(), previous.clone());
        context
            .config
            .entry("planPermissionBaseline".into())
            .or_insert(previous);
        context
            .config
            .insert("sessionPermissionMode".into(), "plan".into());
        context.runtime_config.permission_mode = "plan".into();
        context.runtime_config.project.permission_mode = "plan".into();
        context
            .config
            .insert("permissionMode".into(), "plan".into());
        context
            .config
            .insert("permission_mode".into(), "plan".into());
    }
    let enable_only = matches!(arg, "on" | "true" | "1" | "enable" | "enabled");
    if !arg.is_empty() && arg != "open" && !enable_only {
        return Ok(format!(
            "Plan mode\npermission_mode=plan\nshould_query=true\ndescription={arg}"
        ));
    }
    if (enabled && arg.is_empty()) || enable_only {
        return Ok("Enabled plan mode\npermission_mode=plan".into());
    }

    let plan_path = current_plan_file_path(context)?;
    if arg == "open" {
        // 确保计划文件存在
        if !plan_path.exists() {
            if let Some(parent) = plan_path.parent() {
                fs::create_dir_all(parent).map_err(|error| CliError::Config {
                    reason: t_with_params(
                        "cli.plan.cannotCreateDirectory",
                        &[("error", &error.to_string())],
                    ),
                })?;
            }
            fs::write(&plan_path, "").map_err(|error| CliError::Config {
                reason: t_with_params(
                    "cli.plan.cannotCreateFile",
                    &[("error", &error.to_string())],
                ),
            })?;
        }
        open_in_editor(&plan_path)?;
        return Ok([
            t("cli.plan.openedInEditor"),
            format!("plan_path={}", plan_path.display()),
            "editor_runtime=migrated".to_string(),
        ]
        .join("\n"));
    }
    let plan_content = match fs::read_to_string(&plan_path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => {
            return Err(CliError::Config {
                reason: t_with_params(
                    "cli.plan.cannotReadPlan",
                    &[
                        ("path", &plan_path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                ),
            });
        }
    };
    if plan_content.trim().is_empty() {
        return Ok(format!(
            "Already in plan mode. No plan written yet.\nplan_path={}",
            plan_path.display()
        ));
    }
    Ok(format!(
        "Current Plan\n{}\n\n{}",
        plan_path.display(),
        plan_content.trim_end()
    ))
}

#[cfg(test)]
fn render_plan_cli_boundary(
    context: &CliContext,
    toggle: Option<&str>,
) -> Result<String, CliError> {
    let arg = toggle.unwrap_or_default().trim();
    if matches!(arg, "off" | "false" | "0" | "disable" | "disabled") {
        return Err(CliError::Config {
            reason: "/plan does not disable plan mode in the legacy TS command; use permission-mode/config commands instead of a fake plan: disabled state".to_string(),
        });
    }

    if is_plan_mode(context) {
        if arg == "open" {
            let plan_path = current_plan_file_path(context)?;
            // 确保计划文件存在
            if !plan_path.exists() {
                if let Some(parent) = plan_path.parent() {
                    fs::create_dir_all(parent).map_err(|error| CliError::Config {
                        reason: t_with_params(
                            "cli.plan.createDirFailed",
                            &[("error", &error.to_string())],
                        ),
                    })?;
                }
                fs::write(&plan_path, "").map_err(|error| CliError::Config {
                    reason: t_with_params(
                        "cli.plan.createFileFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
            }
            open_in_editor(&plan_path)?;
            return Ok([
                t("cli.plan.openedInEditor"),
                format!("plan_path={}", plan_path.display()),
                "editor_runtime=migrated".to_string(),
            ]
            .join("\n"));
        }
        let plan_path = current_plan_file_path(context)?;
        let plan_content = fs::read_to_string(&plan_path).unwrap_or_default();
        if plan_content.trim().is_empty() {
            return Ok(format!(
                "Already in plan mode. No plan written yet.\nplan_path={}",
                plan_path.display()
            ));
        }
        return Ok(format!(
            "Current Plan\n{}\n\n{}",
            plan_path.display(),
            plan_content.trim_end()
        ));
    }

    Err(CliError::Config {
        reason: t("plan.failClosed"),
    })
}

fn is_plan_mode(context: &CliContext) -> bool {
    context.runtime_config.permission_mode == "plan"
        || context
            .config
            .get("permissionMode")
            .is_some_and(|value| value == "plan")
        || context
            .config
            .get("permission_mode")
            .is_some_and(|value| value == "plan")
}

fn current_plan_file_path(context: &CliContext) -> Result<std::path::PathBuf, CliError> {
    let session_id = explicit_current_session_id(context).ok_or_else(|| CliError::Config {
        reason: t("cli.plan.failClosedSessionId"),
    })?;
    let session_id = SessionId::new(session_id).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.currentSessionIdInvalidForPlan",
            &[("error", &error.to_string())],
        ),
    })?;
    crate::runtime::session_plan_file_path_for_runtime(context, &session_id)
}

fn explicit_current_session_id(context: &CliContext) -> Option<String> {
    CURRENT_SESSION_ID_KEYS.iter().find_map(|key| {
        context.config.get(*key).and_then(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_cli_persists_shared_mode_and_respects_write_denial() {
        let root = std::env::temp_dir().join(format!("poem-plan-cli-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        // Keep project/local resolution inside this fixture rather than an
        // ancestor of the profile's temporary directory.
        std::fs::create_dir_all(root.join(".poem")).unwrap();
        std::fs::write(root.join(".poem/settings.json"), "{}").unwrap();
        std::fs::write(root.join(".poemrc.json"), "{}").unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.runtime_config.settings_sources.clear();
        context.runtime_config.loaded_files.clear();
        context.allow_write = false;
        assert!(render_plan(&mut context, None).is_err());
        assert!(!root.join(".poem/settings.local.json").exists());
        context.allow_write = true;
        assert!(
            render_plan(&mut context, None)
                .unwrap()
                .contains("Enabled plan mode")
        );
        assert_eq!(context.runtime_config.permission_mode, "plan");
        assert!(root.join(".poem/settings.local.json").is_file());
        render_plan(&mut context, Some("off")).unwrap();
        assert_eq!(context.runtime_config.permission_mode, "ask");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn plan_tui_session_runtime_enables_plan_mode() {
        let mut context = CliContext::snapshot();
        let output = render_plan_for_tui(&mut context, None).unwrap();
        assert!(output.contains("Enabled plan mode"));
        assert_eq!(context.runtime_config.permission_mode, "plan");
        assert_eq!(
            context.config.get("permissionMode").map(String::as_str),
            Some("plan")
        );
    }

    #[test]
    fn plan_off_fails_closed_instead_of_fake_disabled_state() {
        let mut context = CliContext::snapshot();
        let error = render_plan_cli_boundary(&mut context, Some("off")).unwrap_err();
        assert!(error.to_string().contains("does not disable plan mode"));
    }

    #[test]
    fn plan_show_current_plan_when_already_in_plan_mode() {
        let mut context = CliContext::snapshot();
        context.runtime_config.permission_mode = "plan".to_string();
        let root = std::env::temp_dir().join(format!(
            "poem-cli-plan-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        context.workspace_root = root.clone();
        context.runtime_config.project.plans_directory = Some("plans".to_string());
        let session_id = SessionId::new("11111111-1111-4111-8111-111111111111").unwrap();
        context.config.insert(
            "currentSessionId".to_string(),
            session_id.as_str().to_string(),
        );
        let plan_path =
            crate::runtime::session_plan_file_path_for_runtime(&context, &session_id).unwrap();
        std::fs::write(&plan_path, "1. Inspect\n2. Patch\n3. Verify\n").unwrap();

        let output = render_plan_for_tui(&mut context, None).unwrap();

        assert!(output.contains("Current Plan"));
        assert!(output.contains("1. Inspect"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn plan_open_launches_editor() {
        let editor = if cfg!(target_os = "windows") {
            "cmd /C exit 0"
        } else {
            "true"
        };
        unsafe { std::env::set_var("EDITOR", editor) };
        let mut context = CliContext::snapshot();
        context.runtime_config.permission_mode = "plan".to_string();
        context.config.insert(
            "currentSessionId".to_string(),
            "22222222-2222-4222-8222-222222222222".to_string(),
        );
        let result = render_plan_for_tui(&mut context, Some("open"));
        assert!(result.is_ok());
        let output = result.unwrap();
        assert!(output.contains("editor_runtime=migrated"));
        assert!(output.contains("Opened plan in editor"));
        unsafe { std::env::remove_var("EDITOR") };
    }

    #[test]
    fn plan_show_fails_closed_without_current_session_runtime() {
        let mut context = CliContext::snapshot();
        context.runtime_config.permission_mode = "plan".to_string();
        let error = render_plan_for_tui(&mut context, None).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("plan: fail-closed"));
        assert!(message.contains("will not use context.sessions snapshot fallback"));
    }
}
