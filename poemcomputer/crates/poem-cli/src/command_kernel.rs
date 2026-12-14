//! Executable command operations shared by GUI, TUI and CLI renderers.
use crate::{CliContext, CliError};
use poem_i18n::t;
pub const SHARED_HOST_COMMANDS: &[&str] = &[
    "add-dir",
    "advisor",
    "doctor",
    "debug",
    "stuck",
    "brief",
    "session",
    "config",
    "cost",
    "usage",
    "stats",
    "status",
    "model",
    "theme",
    "output-style",
    "effort",
    "fast",
    "statusline",
    "diff",
    "insights",
    "mcp",
    "ide",
    "bridge",
    "remote-setup",
    "plugin",
    "context",
    "permissions",
    "hooks",
    "commit",
    "commit-push-pr",
    "review",
    "simplify",
    "pr-comments",
    "security-review",
    "init",
    "init-verifiers",
    "install-slack-app",
    "install",
    "install-github-app",
    "login",
    "logout",
    "upgrade",
    "release-notes",
    "reload-plugins",
    "vim",
    "feedback",
    "heapdump",
    "chrome",
    "computer",
    "desktop",
    "mobile",
    "buddy",
    "stickers",
    "tasks",
    "extra-usage",
    "keybindings",
    "remote-env",
    "sandbox",
    "ultrareview",
    "terminal-setup",
    "passes",
    "rate-limit-options",
    "btw",
    "tag",
    "privacy-settings",
    "voice",
    "memory",
    "agents",
    "auth",
    "plan-execute",
    "plan-resume",
];
pub fn execute_host(
    context: &mut CliContext,
    name: &str,
    args: &[String],
) -> Result<String, CliError> {
    let first_arg = args.first().map(String::as_str);
    if matches!(
        name,
        "advisor"
            | "model"
            | "theme"
            | "output-style"
            | "effort"
            | "fast"
            | "voice"
            | "privacy-settings"
            | "remote-env"
            | "buddy"
            | "mobile"
            | "pr-comments"
            | "security-review"
            | "session"
    ) && args.len() > 1
        || matches!(
            name,
            "brief"
                | "cost"
                | "stats"
                | "status"
                | "context"
                | "permissions"
                | "hooks"
                | "logout"
                | "release-notes"
                | "reload-plugins"
                | "extra-usage"
                | "keybindings"
                | "heapdump"
                | "passes"
                | "rate-limit-options"
                | "terminal-setup"
        ) && !args.is_empty()
    {
        return Err(CliError::InvalidInput {
            reason: format!("/{name}: unexpected extra arguments"),
        });
    }

    match name {
        "add-dir" => crate::add_dir::render_add_dir(context, &args.join(" ")),
        "advisor" => crate::advisor::render_advisor(context, first_arg),
        "doctor" if args.is_empty() => Ok(crate::doctor::render_doctor(context)),
        "doctor" | "debug" | "stuck" => execute_cli(context, name, args),
        "brief" => crate::command::render_brief_command_like_ts(context),
        "session" => crate::session::render_remote_session_info(context, first_arg),
        "config" if args.is_empty() => crate::config::render_config_list(context),
        "config" | "login" | "memory" => execute_cli(context, name, args),
        "cost" => crate::cost::render_cost(context),
        "usage" if args.len() == 1 && args[0] == "explain" => {
            crate::usage::render_usage_explanation(context)
        }
        "usage" if args.is_empty() => crate::usage::render_usage(context),
        "usage" => Err(CliError::InvalidInput {
            reason: t("cli.commandKernel.usageExplain"),
        }),
        "stats" => crate::stats::render_stats(context),
        "status" => crate::status::render_status(context),
        "model" => crate::model::render_model(context, first_arg),
        "theme" => crate::theme::render_theme(context, first_arg),
        "output-style" => crate::output_style::render_output_style(context, first_arg),
        "effort" => crate::effort::render_effort(context, first_arg),
        "fast" => crate::fast::render_fast(context, first_arg),
        "statusline" => {
            let prompt = args.join(" ");
            crate::statusline::render_statusline(
                context,
                (!prompt.trim().is_empty()).then_some(prompt.trim()),
            )
        }
        "diff" if !args.is_empty() && args != ["stats".to_string()] => {
            Err(CliError::InvalidInput {
                reason: t("cli.commandKernel.diffUsage"),
            })
        }
        "diff" => {
            if matches!(first_arg, Some("stats")) {
                crate::diff::render_diff_stats(context)
            } else {
                crate::diff::render_diff(context)
            }
        }
        "insights" => {
            let joined = args.join(" ");
            crate::insights::render_insights(
                context,
                (!joined.trim().is_empty()).then_some(joined.trim()),
            )
        }
        "mcp"
            if matches!(
                first_arg,
                Some(
                    "list"
                        | "tools"
                        | "resources"
                        | "prompts"
                        | "enable"
                        | "disable"
                        | "approve"
                        | "call"
                        | "read"
                        | "prompt"
                )
            ) =>
        {
            execute_cli(context, name, args)
        }
        "mcp" => {
            let action = args.join(" ");
            crate::mcp::render_mcp_settings_slash_with_runtime(
                context,
                (!action.trim().is_empty()).then_some(action.trim()),
                Some(&context.mcp_runtime),
            )
        }
        "ide" => {
            let action = args.join(" ");
            crate::ide::render_ide(
                context,
                (!action.trim().is_empty()).then_some(action.trim()),
            )
        }
        "bridge" => {
            let action = args.join(" ");
            crate::bridge::render_bridge(
                context,
                (!action.trim().is_empty()).then_some(action.trim()),
            )
        }
        "remote-setup" => {
            let action = args.join(" ");
            crate::bridge::render_remote_setup(
                context,
                (!action.trim().is_empty()).then_some(action.trim()),
            )
        }
        "plugin" => crate::plugin::render_plugin(context, args),
        "context" => crate::context::render_context(context),
        "permissions" => match first_arg {
            // `/permissions preset [<id|name>]`：列出或切换权限预设（个人默认，所有项目生效）。
            Some("preset") | Some("presets") => {
                let user_settings = poem_config::loader::user_settings_file_path();
                match args
                    .get(1)
                    .map(|value| value.trim())
                    .filter(|value| !value.is_empty())
                {
                    None => crate::permission_preset_commands::render_preset_list(&user_settings),
                    Some(_) => {
                        let query = args[1..].join(" ");
                        crate::permission_preset_commands::switch_preset(&user_settings, &query)
                    }
                }
            }
            _ => crate::permissions::render_permissions(context),
        },
        "hooks" => crate::hooks::render_hooks(context),
        "commit" => {
            let message = args.join(" ");
            crate::commit::render_commit(
                context,
                (!message.trim().is_empty()).then_some(message.trim()),
            )
        }
        "commit-push-pr" => {
            let instructions = args.join(" ");
            crate::commit::render_commit_push_pr(
                context,
                (!instructions.trim().is_empty()).then_some(instructions.trim()),
            )
        }
        "simplify" => {
            let scope = args.join(" ");
            crate::simplify::render_simplify(context, (!scope.is_empty()).then_some(scope.as_str()))
        }
        "review" => {
            let args_text = args.join(" ");
            crate::review::render_review(
                context,
                (!args_text.trim().is_empty()).then_some(args_text.trim()),
            )
        }
        "pr-comments" => crate::pr_comments::render_pr_comments(context, first_arg),
        "security-review" => crate::security_review::render_security_review(context, first_arg),
        "init" => crate::init::render_init(context, first_arg),
        "init-verifiers" => {
            let instructions = args.join(" ");
            crate::init_verifiers::render_init_verifiers(
                context,
                (!instructions.trim().is_empty()).then_some(instructions.trim()),
            )
        }
        "install-slack-app" => crate::install_slack_app::render_install_slack_app(context, None),
        "install" => crate::install::render_install(context, args),
        "install-github-app" => crate::install_github_app::render_install_github_app(context, args),

        "logout" => crate::auth::render_logout(context),
        "upgrade" => crate::upgrade::render_upgrade(context),
        "release-notes" => crate::release_notes::render_release_notes(),
        "reload-plugins" => crate::reload_plugins::render_reload_plugins(context),
        "vim" => crate::vim::render_vim(context, first_arg),
        "feedback" => {
            let action = args.join(" ");
            crate::feedback::render_feedback(
                context,
                (!action.is_empty()).then_some(action.as_str()),
            )
        }
        "heapdump" => crate::heapdump::render_heapdump(context),
        "chrome" => crate::chrome::render_chrome(context, first_arg),
        "desktop" => crate::desktop::render_desktop(context, first_arg),
        "mobile" => crate::mobile::render_mobile(context, first_arg),
        "buddy" => crate::buddy::render_buddy(context, first_arg),
        "stickers" => crate::stickers::render_stickers(context, first_arg),
        "tasks" => match args {
            [] => crate::tasks::render_tasks_list(context),
            [op] if op == "list" => crate::tasks::render_tasks_list(context),
            [op, id, title @ ..] if op == "create" && !title.is_empty() => {
                crate::tasks::render_tasks_create(context, id, &title.join(" "))
            }
            [op, id] if op == "stop" => crate::tasks::render_tasks_stop(context, id),
            _ => Err(CliError::InvalidInput {
                reason: t("cli.commandKernel.tasksUsage"),
            }),
        },
        "extra-usage" => crate::extra_usage::render_extra_usage(context),
        "keybindings" => crate::keybindings::render_keybindings(context),
        "remote-env" => crate::remote_env::render_remote_env(context, first_arg),
        "sandbox" => {
            let joined = args.join(" ");
            crate::sandbox_toggle::render_sandbox_toggle(
                context,
                (!joined.trim().is_empty()).then_some(joined.trim()),
            )
        }
        "ultrareview" => {
            let args_text = args.join(" ");
            crate::ultrareview::render_ultrareview(
                context,
                (!args_text.trim().is_empty()).then_some(args_text.trim()),
            )
        }
        "terminal-setup" => crate::terminal_setup::render_terminal_setup(context, None),
        "passes" => crate::passes::render_passes(context),
        "rate-limit-options" => crate::rate_limit_options::render_rate_limit_options(context),
        "btw" => crate::btw::render_btw(context, &args.join(" ")),
        "tag" => {
            if !context
                .config
                .get("USER_TYPE")
                .is_some_and(|value| value == "ant")
            {
                return Err(CliError::InvalidInput {
                    reason: t("error.tui.legacyTagInternalOnly"),
                });
            }
            if args.is_empty() || matches!(first_arg, Some("list" | "--help" | "-h" | "help")) {
                crate::tag::render_tag_list(context)
            } else if matches!(first_arg, Some("create")) {
                crate::tag::render_tag_set(
                    context,
                    args.iter()
                        .skip(1)
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                        .as_str(),
                )
            } else {
                crate::tag::render_tag_set(context, &args.join(" "))
            }
        }
        "privacy-settings" => crate::privacy_settings::render_privacy_settings(context, first_arg),
        "voice" => crate::voice::render_voice(context, first_arg),
        _ => {
            let mut argv = vec!["poem".to_string(), name.to_string()];
            argv.extend_from_slice(args);
            let parsed = crate::args::parse_cli_args_with_features(
                argv,
                crate::args::CliFeatureSnapshot {
                    user_type_ant: context
                        .config
                        .get("USER_TYPE")
                        .is_some_and(|value| value == "ant"),
                    fork_subagent: false,
                },
            )?;
            let output = crate::run_cli(parsed.command, context)?;
            if output.code != 0 {
                return Err(CliError::InvalidInput {
                    reason: output.stderr,
                });
            }
            Ok(output.stdout)
        }
    }
}

fn execute_cli(context: &mut CliContext, name: &str, args: &[String]) -> Result<String, CliError> {
    let mut argv = vec!["poem".to_string(), name.to_string()];
    argv.extend_from_slice(args);
    let output = crate::run_cli(
        crate::args::parse_cli_args_with_features(
            argv,
            crate::args::CliFeatureSnapshot {
                user_type_ant: context
                    .config
                    .get("USER_TYPE")
                    .is_some_and(|value| value == "ant"),
                fork_subagent: false,
            },
        )?
        .command,
        context,
    )?;
    if output.code != 0 {
        return Err(CliError::InvalidInput {
            reason: output.stderr,
        });
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn config_source_creates_first_settings_file_and_respects_write_permission() {
        let root =
            std::env::temp_dir().join(format!("poem-command-source-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());
        context.runtime_config.settings_sources.clear();
        context.runtime_config.loaded_files.clear();
        let args = ["set", "model", "verified-model", "--source", "local"].map(String::from);
        context.allow_write = false;
        assert!(execute_host(&mut context, "config", &args).is_err());
        assert!(!root.join(".poem/settings.local.json").exists());
        context.allow_write = true;
        execute_host(&mut context, "config", &args).unwrap();
        let settings: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join(".poem/settings.local.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(settings["api"]["model"], "verified-model");
        assert_eq!(
            context.runtime_config.project.api.model.as_deref(),
            Some("verified-model")
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn invalid_mcp_login_and_view_arguments_fail_before_external_operations() {
        let mut context = CliContext::snapshot();
        for (name, args) in [
            ("mcp", vec!["tools", "ignored"]),
            ("login", vec!["--api-key"]),
            ("diff", vec!["unknown"]),
            ("status", vec!["ignored"]),
        ] {
            assert!(
                execute_host(
                    &mut context,
                    name,
                    &args.into_iter().map(String::from).collect::<Vec<_>>()
                )
                .is_err(),
                "{name}"
            );
        }
    }
}
