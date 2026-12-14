use crate::CliContext;
use poem_config::schema::{FileSuggestionConfig, StatusLineConfig};
use poem_config::{ResolvedSettingSourceKind, ResolvedSettingsSource};
use poem_i18n::t_with_params;
use poem_shell::{ControlledProcessExecutor, ControlledProcessRequest, ShellKind};
use serde::Serialize;
use std::ffi::OsString;
use std::time::Duration;

const HELPER_TIMEOUT: Duration = Duration::from_secs(5);
const HELPER_OUTPUT_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusLineCommandInput {
    pub session_id: String,
    pub cwd: String,
    pub permission_mode: String,
    pub model: StatusLineModelInput,
    pub workspace: StatusLineWorkspaceInput,
    pub version: String,
    pub message_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusLineModelInput {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StatusLineWorkspaceInput {
    pub current_dir: String,
    pub project_dir: String,
    pub added_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileSuggestionCommandInput {
    pub query: String,
    pub cwd: String,
}

pub fn execute_status_line_command(
    context: &CliContext,
    input: &StatusLineCommandInput,
) -> Option<String> {
    let command = effective_status_line_command(context)?;
    let output = execute_json_helper(context, &command.command, input, "status_line").ok()?;
    if output.exit_code != Some(0) || output.timed_out || output.cancelled {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.is_empty()).then_some(text)
}

pub fn execute_file_suggestion_command(
    context: &CliContext,
    input: &FileSuggestionCommandInput,
) -> Vec<String> {
    let Some(command) = effective_file_suggestion_command(context) else {
        return Vec::new();
    };
    let Ok(output) = execute_json_helper(context, &command.command, input, "file_suggestion")
    else {
        return Vec::new();
    };
    if output.exit_code != Some(0) || output.timed_out || output.cancelled {
        return Vec::new();
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(2_000)
        .map(ToString::to_string)
        .collect()
}

pub fn status_line_padding(context: &CliContext) -> usize {
    effective_status_line_command(context)
        .and_then(|config| config.padding)
        .unwrap_or(0)
        .max(0) as usize
}

fn execute_json_helper<T: Serialize>(
    context: &CliContext,
    command: &str,
    input: &T,
    label: &str,
) -> Result<poem_shell::ControlledProcessOutput, String> {
    // Check live authorization before resolving shells: Windows host resolution
    // can itself launch an interpreter, even when the helper will be denied.
    let sandbox = crate::runtime::sandbox_options_for_context(context)?;
    ControlledProcessExecutor::check_sandbox_options(Some(&sandbox))?;
    let shell = ShellKind::resolve_default(context.runtime_config.project.default_shell.as_deref());
    let preferences = context
        .runtime_config
        .project
        .legacy_extra
        .get("runtimePreferences");
    let env = crate::runtime::configured_process_environment(preferences)?;
    let key = if shell == ShellKind::Bash {
        "bashPath"
    } else {
        "powershellPath"
    };
    let configured = preferences
        .and_then(|p| p.get(key))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty());
    let native = || -> Result<(std::path::PathBuf, Vec<&'static str>), String> {
        Ok(if let Some(path) = configured {
            (
                std::path::PathBuf::from(path),
                if shell == ShellKind::Bash {
                    vec!["-lc"]
                } else {
                    vec!["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]
                },
            )
        } else if context.runtime_config.project.default_shell.is_some() {
            shell.try_explicit_program_and_args().ok_or_else(|| {
                t_with_params(
                    "cli.hookCommands.shellUnavailable",
                    &[("shell", shell.name())],
                )
            })?
        } else {
            shell
                .try_program_and_args_for_command(command)
                .ok_or_else(|| shell.unavailable_reason())?
        })
    };
    let (program, prefix) = if preferences
        .and_then(|p| p.get("environment"))
        .and_then(serde_json::Value::as_str)
        == Some("wsl")
    {
        let mut request =
            poem_shell::ShellRequest::new(ShellKind::Bash, command, context.workspace_root.clone());
        request.env = env.clone();
        request.timeout = HELPER_TIMEOUT;
        poem_shell::wsl::command(&request, &context.workspace_root, None, &[])
            .map_err(|e| e.to_string())?
    } else {
        let (program, args) = native()?;
        (program, args.into_iter().map(str::to_owned).collect())
    };
    let mut args = prefix.into_iter().map(OsString::from).collect::<Vec<_>>();
    args.push(OsString::from(command));
    let stdin = serde_json::to_vec(input).map_err(|error| error.to_string())?;
    let mut process = ControlledProcessRequest::new(program)
        .with_args(args)
        .with_stdin(stdin)
        .with_timeout(HELPER_TIMEOUT)
        .with_max_output_bytes(HELPER_OUTPUT_LIMIT)
        .with_execution_label(label)
        .with_cancellation_token(poem_shell::ShellCancellationToken::new());
    process.cwd = Some(context.workspace_root.clone());
    process.sandbox_options = Some(sandbox);
    process.env = env
        .into_iter()
        .map(|(key, value)| (OsString::from(key), OsString::from(value)))
        .collect();
    ControlledProcessExecutor.execute(process)
}

fn effective_status_line_command(context: &CliContext) -> Option<StatusLineConfig> {
    effective_command_config(
        context,
        |source| source.config.status_line.clone(),
        || context.runtime_config.project.status_line.clone(),
    )
}

fn effective_file_suggestion_command(context: &CliContext) -> Option<FileSuggestionConfig> {
    effective_command_config(
        context,
        |source| source.config.file_suggestion.clone(),
        || context.runtime_config.project.file_suggestion.clone(),
    )
}

fn effective_command_config<T: Clone + PartialEq>(
    context: &CliContext,
    from_source: impl Fn(&ResolvedSettingsSource) -> Option<T>,
    from_merged: impl FnOnce() -> Option<T>,
) -> Option<T> {
    let policy = context
        .runtime_config
        .settings_sources
        .iter()
        .rev()
        .find(|source| source.source == ResolvedSettingSourceKind::PolicySettings);
    if policy.is_some_and(|source| source.config.disable_all_hooks == Some(true)) {
        return None;
    }

    // 所有基于命令的辅助工具都是钩子执行入口。无论最终采用哪个设置来源，
    // 交互会话都必须先通过工作区信任边界。
    if context.interactive && !crate::workspace_trust::is_workspace_trusted(context) {
        return None;
    }

    let managed_only = policy
        .is_some_and(|source| source.config.allow_managed_hooks_only == Some(true))
        || (context.runtime_config.project.disable_all_hooks == Some(true)
            && !policy.is_some_and(|source| source.config.disable_all_hooks == Some(true)));
    if managed_only {
        return policy.and_then(from_source);
    }

    from_merged()
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_config::{ProjectConfig, ResolvedConfig};

    fn status(command: &str) -> StatusLineConfig {
        StatusLineConfig {
            kind: "command".to_string(),
            command: command.to_string(),
            padding: Some(1),
        }
    }

    #[test]
    fn required_sandbox_rejects_helper_before_interpreter_resolution() {
        let root = tempfile::tempdir().unwrap();
        let mut project = ProjectConfig::default();
        project.default_shell = Some("powershell".into());
        project.legacy_extra.insert(
            "runtimePreferences".into(),
            serde_json::json!({
                "powershellPath": root.path().join("missing-shell.exe")
            }),
        );
        let context = CliContext::from_runtime_config(ResolvedConfig::new(project, vec![]))
            .with_workspace_root(root.path());
        let error = execute_json_helper(
            &context,
            "echo should-not-run",
            &serde_json::json!({}),
            "sandbox-test",
        )
        .unwrap_err();
        assert!(error.contains("host execution permission"), "{error}");
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn helper_commands_inherit_filesystem_denies() {
        let root = tempfile::tempdir().unwrap();
        let mut project = ProjectConfig::default();
        project.sandbox =
            Some(serde_json::json!({"enabled":false,"filesystem":{"denyRead":["secrets"]}}));
        let context = CliContext::from_runtime_config(ResolvedConfig::new(project, vec![]))
            .with_workspace_root(root.path());
        let error = execute_json_helper(
            &context,
            "echo should-not-run",
            &serde_json::json!({}),
            "deny-test",
        )
        .unwrap_err();
        assert!(error.contains("deny roots"), "{error}");
    }

    #[test]
    fn interactive_project_helper_fails_closed_without_workspace_trust() {
        let mut project = ProjectConfig::default();
        project.status_line = Some(status("project-command"));
        let sources = vec![ResolvedSettingsSource::new(
            ResolvedSettingSourceKind::ProjectSettings,
            project.clone(),
            None,
        )];
        let mut context = CliContext::from_runtime_config(ResolvedConfig::new_with_sources(
            project,
            Vec::new(),
            sources,
        ));
        context.interactive = true;
        assert_eq!(effective_status_line_command(&context), None);
    }

    #[test]
    fn interactive_project_helper_runs_after_session_workspace_trust() {
        let mut project = ProjectConfig::default();
        project.status_line = Some(status("project-command"));
        let sources = vec![ResolvedSettingsSource::new(
            ResolvedSettingSourceKind::ProjectSettings,
            project.clone(),
            None,
        )];
        let mut context = CliContext::from_runtime_config(ResolvedConfig::new_with_sources(
            project,
            Vec::new(),
            sources,
        ));
        context.interactive = true;
        context.config.insert(
            crate::workspace_trust::SESSION_WORKSPACE_TRUST_KEY.to_string(),
            "true".to_string(),
        );
        assert_eq!(
            effective_status_line_command(&context)
                .map(|config| config.command)
                .as_deref(),
            Some("project-command")
        );
    }

    #[test]
    fn managed_only_uses_policy_helper_instead_of_merged_user_helper() {
        let mut user = ProjectConfig::default();
        user.status_line = Some(status("user-command"));
        let mut policy = ProjectConfig::default();
        policy.status_line = Some(status("policy-command"));
        policy.allow_managed_hooks_only = Some(true);
        let merged = user.merge(&policy);
        let sources = vec![
            ResolvedSettingsSource::new(ResolvedSettingSourceKind::UserSettings, user, None),
            ResolvedSettingsSource::new(ResolvedSettingSourceKind::PolicySettings, policy, None),
        ];
        let context = CliContext::from_runtime_config(ResolvedConfig::new_with_sources(
            merged,
            Vec::new(),
            sources,
        ));
        assert_eq!(
            effective_status_line_command(&context)
                .map(|config| config.command)
                .as_deref(),
            Some("policy-command")
        );
    }

    #[test]
    fn policy_disable_all_hooks_blocks_managed_helper() {
        let mut policy = ProjectConfig::default();
        policy.status_line = Some(status("policy-command"));
        policy.disable_all_hooks = Some(true);
        let sources = vec![ResolvedSettingsSource::new(
            ResolvedSettingSourceKind::PolicySettings,
            policy.clone(),
            None,
        )];
        let context = CliContext::from_runtime_config(ResolvedConfig::new_with_sources(
            policy,
            Vec::new(),
            sources,
        ));
        assert_eq!(effective_status_line_command(&context), None);
    }
}
