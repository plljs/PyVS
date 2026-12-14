//! PoemAI slash 命令系统。
//!
//! 本 crate 重建 REPL `/command` 的解析、注册表和动作边界。

pub mod action;
pub mod command;
pub mod error;
pub mod parser;
pub mod registry;

pub use action::{SlashAction, SlashRuntime};
pub use command::SlashCommand;
pub use error::SlashError;
pub use parser::parse_slash_command;
pub use registry::{SlashFeatureSnapshot, SlashRegistry};

#[cfg(test)]
mod tests {
    use super::{SlashAction, SlashRegistry, SlashRuntime, parse_slash_command};
    use crate::registry::SlashFeatureSnapshot;

    #[test]
    fn builtin_lookup_and_execution_agree_on_case() {
        let registry = SlashRegistry::with_builtin();
        assert_eq!(registry.lookup("/PLAN"), Some("plan".into()));
        assert!(
            matches!(registry.execute("/PLAN inspect workspace", &mut SlashRuntime::snapshot()).unwrap(), SlashAction::RunHostCommand {name,..} if name == "plan")
        );
        assert_eq!(registry.lookup("/QUIT"), Some("exit".into()));
    }

    #[test]
    fn goals_compositions_and_external_resume_are_real_host_actions() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert!(
            matches!(registry.execute("/goal start verify", &mut runtime).unwrap(), SlashAction::RunHostCommand { name, .. } if name == "goal")
        );
        assert!(
            matches!(registry.execute("/compose --skills test verify", &mut runtime).unwrap(), SlashAction::RunHostCommand { name, .. } if name == "compose")
        );
        assert!(matches!(
            registry
                .execute(r#"/resume "D:\other project\session.jsonl""#, &mut runtime)
                .unwrap(),
            SlashAction::ResumeSession(_)
        ));
    }

    /// 校验 slash 解析保留命令和参数。
    #[test]
    fn parser_extracts_command() {
        let parsed = parse_slash_command("/config get model").unwrap();
        assert_eq!(parsed.name, "config");
        assert_eq!(parsed.args, vec!["get", "model"]);
        assert_eq!(parsed.args_raw, "get model");
        assert!(!parsed.is_mcp);
    }

    /// 校验 config 命令由宿主执行真实配置 renderer。
    #[test]
    fn registry_routes_config_to_host_runtime() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry
            .execute("/config set theme light", &mut runtime)
            .unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "config" && args == &["set".to_string(), "theme".to_string(), "light".to_string()]
        ));
        assert_ne!(runtime.config.get("theme"), Some(&"light".to_string()));
    }

    /// 校验 TS `/doctor` 在 DISABLE_DOCTOR_COMMAND truthy 时不注册/显示。
    #[test]
    fn registry_gates_doctor_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: false,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: true,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(disabled.lookup("/doctor"), None);
        assert!(!disabled.complete("/doc").contains(&"doctor".to_string()));
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "doctor")
        );
        assert!(disabled.execute("/doctor", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin();
        assert_eq!(enabled.lookup("/doctor"), Some("doctor".to_string()));
        assert!(enabled.complete("/doc").contains(&"doctor".to_string()));
        assert!(enabled.list().into_iter().any(|info| info.name == "doctor"));
    }

    /// 校验 TS `/login` 在 DISABLE_LOGIN_COMMAND truthy 时不注册/显示。
    #[test]
    fn registry_gates_login_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: false,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: true,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(disabled.lookup("/login"), None);
        assert!(!disabled.complete("/logi").contains(&"login".to_string()));
        assert!(!disabled.list().into_iter().any(|info| info.name == "login"));
        assert!(disabled.execute("/login", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin();
        assert_eq!(enabled.lookup("/login"), Some("login".to_string()));
        assert!(enabled.complete("/logi").contains(&"login".to_string()));
        assert!(enabled.list().into_iter().any(|info| info.name == "login"));
    }

    /// 校验 TS `/logout` 在 DISABLE_LOGOUT_COMMAND truthy 时不注册/显示。
    #[test]
    fn registry_gates_logout_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: false,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(disabled.lookup("/logout"), None);
        assert!(!disabled.complete("/logo").contains(&"logout".to_string()));
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "logout")
        );
        assert!(disabled.execute("/logout", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin();
        assert_eq!(enabled.lookup("/logout"), Some("logout".to_string()));
        assert!(enabled.complete("/logo").contains(&"logout".to_string()));
        assert!(enabled.list().into_iter().any(|info| info.name == "logout"));
    }

    /// 校验 TS `/install-github-app` 在 DISABLE_INSTALL_GITHUB_APP_COMMAND truthy 时不注册/显示。
    #[test]
    fn registry_gates_install_github_app_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: false,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(disabled.lookup("/install-github-app"), None);
        assert!(
            !disabled
                .complete("/install-g")
                .contains(&"install-github-app".to_string())
        );
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "install-github-app")
        );
        assert!(
            disabled
                .execute("/install-github-app", &mut runtime)
                .is_err()
        );

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            install_github_app_visible: true,
            ..SlashFeatureSnapshot::default()
        });
        assert_eq!(
            enabled.lookup("/install-github-app"),
            Some("install-github-app".to_string())
        );
        assert!(
            enabled
                .complete("/install-g")
                .contains(&"install-github-app".to_string())
        );
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "install-github-app")
        );
    }

    /// 校验 TS `/feedback` 与 `/bug` alias 在 feedback gate 禁用时不注册/显示。
    #[test]
    fn registry_gates_feedback_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: false,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        for input in ["/feedback", "/bug"] {
            assert_eq!(disabled.lookup(input), None);
            assert!(disabled.execute(input, &mut runtime).is_err());
        }
        assert!(!disabled.complete("/feed").contains(&"feedback".to_string()));
        assert!(!disabled.complete("/bu").contains(&"feedback".to_string()));
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "feedback")
        );

        let enabled = SlashRegistry::with_builtin();
        assert_eq!(enabled.lookup("/feedback"), Some("feedback".to_string()));
        assert_eq!(enabled.lookup("/bug"), Some("feedback".to_string()));
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "feedback" && info.aliases.contains(&"bug".to_string()))
        );
    }

    /// 校验 TS `/upgrade` 在 disable env 或 enterprise 订阅下不注册/显示。
    #[test]
    fn registry_gates_upgrade_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: false,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(disabled.lookup("/upgrade"), None);
        assert!(!disabled.complete("/upg").contains(&"upgrade".to_string()));
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "upgrade")
        );
        assert!(disabled.execute("/upgrade", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin();
        assert_eq!(enabled.lookup("/upgrade"), Some("upgrade".to_string()));
        assert!(enabled.complete("/upg").contains(&"upgrade".to_string()));
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "upgrade")
        );
    }

    /// 校验 TS `/privacy-settings` 只有 consumer subscriber 才注册/显示。
    #[test]
    fn registry_gates_privacy_settings_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/privacy-settings"), None);
        assert!(
            !disabled
                .complete("/privacy")
                .contains(&"privacy-settings".to_string())
        );
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "privacy-settings")
        );
        assert!(disabled.execute("/privacy-settings", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: true,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(
            enabled.lookup("/privacy-settings"),
            Some("privacy-settings".to_string())
        );
        assert!(
            enabled
                .complete("/privacy")
                .contains(&"privacy-settings".to_string())
        );
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "privacy-settings")
        );

        let action = enabled.execute("/privacy-settings", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "privacy-settings" && args.is_empty()
        ));
    }

    /// 校验 TS `/extra-usage` 只有 overage provisioning allowed 时才注册/显示。
    #[test]
    fn registry_gates_extra_usage_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/extra-usage"), None);
        assert!(
            !disabled
                .complete("/extra")
                .contains(&"extra-usage".to_string())
        );
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "extra-usage")
        );
        assert!(disabled.execute("/extra-usage", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: true,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(
            enabled.lookup("/extra-usage"),
            Some("extra-usage".to_string())
        );
        assert!(
            enabled
                .complete("/extra")
                .contains(&"extra-usage".to_string())
        );
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "extra-usage")
        );

        let action = enabled.execute("/extra-usage", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "extra-usage" && args.is_empty()
        ));
    }

    /// 校验解析器保留 TS `parseSlashCommand` 的 MCP 标记和原始参数空白语义。
    #[test]
    fn parser_preserves_legacy_mcp_marker_and_raw_args() {
        let parsed = parse_slash_command("/mcp:tool (MCP)  arg  two").unwrap();
        assert_eq!(parsed.name, "mcp:tool (MCP)");
        assert!(parsed.is_mcp);
        assert_eq!(parsed.args_raw, " arg  two");
        assert_eq!(parsed.args, vec!["arg", "two"]);
    }

    /// 校验注册表可以执行 help。
    #[test]
    fn registry_runs_help() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/help", &mut runtime).unwrap();
        assert!(matches!(action, SlashAction::RenderText(_)));
    }

    /// 校验空前缀补全也遵守 hidden 规则，避免隐藏命令泄漏到 typeahead。
    #[test]
    fn registry_empty_completion_filters_hidden_commands() {
        let registry = SlashRegistry::with_builtin();
        let completions = registry.complete("");

        assert!(completions.contains(&"help".to_string()));
        for hidden in ["heapdump", "output-style", "passes", "rate-limit-options"] {
            assert!(
                !completions.contains(&hidden.to_string()),
                "empty completion leaked hidden command: {hidden}"
            );
        }
    }

    /// 校验取消边界生效。
    #[test]
    fn cancelled_runtime_fails() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        runtime.cancelled = true;
        assert!(registry.execute("/help", &mut runtime).is_err());
    }

    /// 校验 compact 命令。
    #[test]
    fn registry_runs_compact() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/compact", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "compact" && args.is_empty()
        ));
    }

    /// 校验 TS `/compact` 在 DISABLE_COMPACT truthy 时不注册/显示。
    #[test]
    fn registry_gates_compact_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: false,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(disabled.lookup("/compact"), None);
        assert!(!disabled.complete("/comp").contains(&"compact".to_string()));
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "compact")
        );
        assert!(disabled.execute("/compact", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin();
        assert_eq!(enabled.lookup("/compact now"), Some("compact".to_string()));
        assert!(enabled.complete("/comp").contains(&"compact".to_string()));
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "compact")
        );
    }

    /// 校验 model 命令。
    #[test]
    fn registry_runs_model() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/model gpt-4", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "model" && args == &vec!["gpt-4".to_string()]
        ));
        assert_ne!(runtime.config.get("model"), Some(&"gpt-4".to_string()));
    }

    /// 校验 theme 命令。
    #[test]
    fn registry_runs_theme() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/theme light", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "theme" && args == &vec!["light".to_string()]
        ));
        assert_eq!(runtime.config.get("theme"), None);
    }

    /// 校验 vim 命令。
    #[test]
    fn registry_runs_vim() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/vim on", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "vim" && args == &vec!["on".to_string()]
        ));
        assert_eq!(runtime.config.get("vim"), None);
    }

    /// 校验 fast 命令。
    #[test]
    fn registry_runs_fast() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/fast on", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "fast" && args == &vec!["on".to_string()]
        ));
        assert_eq!(runtime.config.get("fast"), None);
    }

    /// 校验 TS `/fast` 在 fast mode 被禁用时不注册/显示。
    #[test]
    fn registry_gates_fast_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: false,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: true,
            bridge_visible: true,
            thinkback_visible: true,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/fast"), None);
        assert!(!disabled.complete("/fa").contains(&"fast".to_string()));
        assert!(!disabled.list().into_iter().any(|info| info.name == "fast"));
        assert!(disabled.execute("/fast on", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin();
        assert_eq!(enabled.lookup("/fast on"), Some("fast".to_string()));
        assert!(enabled.complete("/fa").contains(&"fast".to_string()));
        assert!(enabled.list().into_iter().any(|info| info.name == "fast"));
    }

    /// 校验 effort 命令。
    #[test]
    fn registry_runs_effort() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/effort high", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "effort" && args == &vec!["high".to_string()]
        ));
        assert_eq!(runtime.config.get("effort"), None);
    }

    /// 校验 color 命令。
    #[test]
    fn registry_runs_color() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/color blue", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "color" && args == &vec!["blue".to_string()]
        ));
        assert_eq!(runtime.config.get("color"), None);
    }

    /// 校验 output-style 命令。
    #[test]
    fn registry_runs_output_style() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry
            .execute("/output-style json", &mut runtime)
            .unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "output-style" && args == &vec!["json".to_string()]
        ));
        assert_eq!(runtime.config.get("output_style"), None);
    }

    /// 校验 export 命令。
    #[test]
    fn registry_runs_export() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/export", &mut runtime).unwrap();
        assert!(matches!(action, SlashAction::Export(None)));
    }

    /// 校验 cost 命令。
    #[test]
    fn registry_runs_cost() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/cost", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "cost" && args.is_empty()
        ));
    }

    /// 校验 TS `/cost` 对 PoemAI subscriber 隐藏、但仍可直接调用；ant 环境由 caller 传可见快照。
    #[test]
    fn registry_hides_cost_for_subscribers_like_ts() {
        let hidden = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: false,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(hidden.lookup("/cost"), Some("cost".to_string()));
        assert!(!hidden.complete("/co").contains(&"cost".to_string()));
        assert!(!hidden.list().into_iter().any(|info| info.name == "cost"));

        let action = hidden.execute("/cost", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "cost" && args.is_empty()
        ));

        let visible = SlashRegistry::with_builtin();
        assert!(visible.complete("/co").contains(&"cost".to_string()));
        assert!(visible.list().into_iter().any(|info| info.name == "cost"));
    }

    /// 校验 stats 命令。
    #[test]
    fn registry_runs_stats() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/stats", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "stats" && args.is_empty()
        ));
    }

    /// 校验 hooks 命令。
    #[test]
    fn registry_runs_hooks() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/hooks", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "hooks" && args.is_empty()
        ));
    }

    /// 校验 files 命令。
    #[test]
    fn registry_runs_files() {
        let registry = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: true,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/files", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "files" && args.is_empty()
        ));
    }

    #[test]
    fn registry_does_not_expose_unmigrated_ts_command_surface() {
        let registry = SlashRegistry::with_builtin();
        for command in [
            "install-slack-app",
            "install-github-app",
            "passes",
            "rate-limit-options",
        ] {
            assert!(
                !registry.list().into_iter().any(|info| info.name == command),
                "unmigrated slash command should not be exposed: /{command}"
            );
        }
        for command in [
            "terminal-setup",
            "btw",
            "review",
            "init",
            "plugin",
            "statusline",
        ] {
            assert!(
                registry.list().into_iter().any(|info| info.name == command),
                "missing slash command /{command}"
            );
        }
    }

    #[test]
    fn registry_does_not_expose_cli_only_install_as_slash_command_like_ts() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(registry.lookup("/install"), None);
        assert!(!registry.complete("/inst").contains(&"install".to_string()));
        assert!(
            !registry
                .list()
                .into_iter()
                .any(|info| info.name == "install")
        );
        assert!(
            registry
                .execute("/install --force stable", &mut runtime)
                .is_err()
        );

        assert_eq!(registry.lookup("/install-github-app"), None);
        assert_eq!(registry.lookup("/install-slack-app"), None);
    }

    #[test]
    fn registry_does_not_expose_ultraplan_without_remote_ccr_runtime() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/ultraplan"), None);
        assert!(
            !disabled
                .complete("/ultra")
                .contains(&"ultraplan".to_string())
        );
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "ultraplan")
        );
        assert!(disabled.execute("/ultraplan", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: true,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(enabled.lookup("/ultraplan"), None);
        assert!(
            !enabled
                .complete("/ultra")
                .contains(&"ultraplan".to_string())
        );
        assert!(
            !enabled
                .list()
                .into_iter()
                .any(|info| info.name == "ultraplan")
        );
        assert!(enabled.execute("/ultraplan", &mut runtime).is_err());
    }

    /// 校验 TS `/advisor` 只有 canUserConfigureAdvisor() 为真时注册/显示。
    #[test]
    fn registry_gates_advisor_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/advisor"), None);
        assert!(!disabled.complete("/adv").contains(&"advisor".to_string()));
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "advisor")
        );
        assert!(disabled.execute("/advisor", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: true,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(enabled.lookup("/advisor"), Some("advisor".to_string()));
        assert!(enabled.complete("/adv").contains(&"advisor".to_string()));
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "advisor")
        );

        let action = enabled.execute("/advisor opus", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "advisor" && args == &vec!["opus".to_string()]
        ));
    }

    /// 校验 TS `/desktop` 与 `/app` alias 只在支持的平台注册。
    #[test]
    fn registry_gates_desktop_visibility_like_ts_supported_platform() {
        let unsupported = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: false,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();
        for input in ["/desktop", "/app"] {
            assert_eq!(unsupported.lookup(input), None);
            assert!(
                unsupported.execute(input, &mut runtime).is_err(),
                "{input} should be gated off on unsupported platforms"
            );
        }
        assert!(
            !unsupported
                .complete("/des")
                .contains(&"desktop".to_string())
        );
        assert!(
            !unsupported
                .list()
                .into_iter()
                .any(|info| info.name == "desktop")
        );

        let supported = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(supported.lookup("/desktop"), Some("desktop".to_string()));
        assert_eq!(supported.lookup("/app"), Some("desktop".to_string()));
        assert!(supported.complete("/des").contains(&"desktop".to_string()));
        assert!(
            supported
                .list()
                .into_iter()
                .any(|info| info.name == "desktop" && info.aliases.contains(&"app".to_string()))
        );

        let action = supported.execute("/app open", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "desktop" && args == &vec!["open".to_string()]
        ));
    }

    /// 校验 TS `/sandbox` platform/enabledPlatforms gate 是 hidden 语义而不是 NotFound。
    #[test]
    fn registry_hides_sandbox_like_ts_platform_hidden_command() {
        let hidden = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: true,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(hidden.lookup("/sandbox"), Some("sandbox".to_string()));
        assert_eq!(
            hidden.lookup("/sandbox-toggle"),
            Some("sandbox".to_string())
        );
        assert!(!hidden.complete("/sand").contains(&"sandbox".to_string()));
        assert!(
            !hidden
                .complete("/sandbox-t")
                .contains(&"sandbox".to_string())
        );
        assert!(!hidden.list().into_iter().any(|info| info.name == "sandbox"));

        let action = hidden
            .execute("/sandbox exclude npm run test:*", &mut runtime)
            .unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "sandbox"
                    && args == &vec![
                        "exclude".to_string(),
                        "npm".to_string(),
                        "run".to_string(),
                        "test:*".to_string()
                    ]
        ));
    }

    /// 校验 TS `/brief` 只有 KAIROS/KAIROS_BRIEF + enable_slash_command 时注册。
    #[test]
    fn registry_gates_brief_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/brief"), None);
        assert!(!disabled.complete("/bri").contains(&"brief".to_string()));
        assert!(!disabled.list().into_iter().any(|info| info.name == "brief"));
        assert!(disabled.execute("/brief", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: true,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(enabled.lookup("/brief"), Some("brief".to_string()));
        assert!(enabled.complete("/bri").contains(&"brief".to_string()));
        assert!(enabled.list().into_iter().any(|info| info.name == "brief"));

        let action = enabled.execute("/brief", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "brief" && args.is_empty()
        ));
    }

    /// 校验旧 `/passes` React/account flow 在 Rust TUI 默认命令面不暴露。
    #[test]
    fn registry_does_not_expose_passes_without_real_runtime() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(registry.lookup("/passes"), None);
        assert!(!registry.complete("/pas").contains(&"passes".to_string()));
        assert!(
            !registry
                .list()
                .into_iter()
                .any(|info| info.name == "passes")
        );
        assert!(registry.execute("/passes", &mut runtime).is_err());
    }

    /// 校验 TS `/remote-env` 只有 subscriber + allow_remote_sessions policy 满足时注册。
    #[test]
    fn registry_gates_remote_env_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/remote-env"), None);
        assert!(
            !disabled
                .complete("/remote-e")
                .contains(&"remote-env".to_string())
        );
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "remote-env")
        );
        assert!(disabled.execute("/remote-env", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: true,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: true,
            voice_visible: false,
        });
        assert_eq!(
            enabled.lookup("/remote-env cloud"),
            Some("remote-env".to_string())
        );
        assert!(
            enabled
                .complete("/remote-e")
                .contains(&"remote-env".to_string())
        );
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "remote-env")
        );

        let action = enabled.execute("/remote-env cloud", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "remote-env" && args == &vec!["cloud".to_string()]
        ));
    }

    /// 校验 TS `/web-setup` 独立于 `/remote-env`，按 GrowthBook + policy gate 注册并路由 remote-setup flow。
    #[test]
    fn registry_gates_web_setup_visibility_like_ts_remote_setup() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/web-setup"), None);
        assert_eq!(disabled.lookup("/remote-setup"), None);
        assert_eq!(disabled.lookup("/remote-env-setup"), None);
        assert!(!disabled.complete("/web").contains(&"web-setup".to_string()));
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "web-setup")
        );
        assert!(disabled.execute("/web-setup", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: true,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(
            enabled.lookup("/web-setup setup"),
            Some("web-setup".to_string())
        );
        assert_eq!(enabled.lookup("/remote-setup setup"), None);
        assert_eq!(enabled.lookup("/remote-env-setup setup"), None);
        assert!(enabled.complete("/web").contains(&"web-setup".to_string()));
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "web-setup")
        );

        let action = enabled.execute("/web-setup setup", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "remote-setup" && args == &vec!["setup".to_string()]
        ));
        assert_eq!(enabled.lookup("/remote-env"), None);
    }

    /// 校验 TS `/remote-control` 只有 BRIDGE_MODE + entitlement 满足时注册，`rc` 指向该命令。
    #[test]
    fn registry_gates_remote_control_bridge_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        for input in ["/remote-control", "/bridge", "/rc"] {
            assert_eq!(disabled.lookup(input), None);
            assert!(disabled.execute(input, &mut runtime).is_err());
        }
        assert!(
            !disabled
                .complete("/remote-c")
                .contains(&"remote-control".to_string())
        );
        assert!(!disabled.complete("/br").contains(&"bridge".to_string()));
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "remote-control" || info.name == "bridge")
        );

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: true,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(
            enabled.lookup("/remote-control status"),
            Some("remote-control".to_string())
        );
        assert_eq!(
            enabled.lookup("/rc status"),
            Some("remote-control".to_string())
        );
        assert_eq!(enabled.lookup("/bridge status"), Some("bridge".to_string()));
        assert!(
            enabled
                .complete("/remote-c")
                .contains(&"remote-control".to_string())
        );
        assert!(enabled.complete("/br").contains(&"bridge".to_string()));
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "remote-control"
                    && info.aliases.contains(&"rc".to_string()))
        );

        let action = enabled.execute("/rc status", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "bridge" && args == &vec!["status".to_string()]
        ));
    }

    /// 校验旧 `/rate-limit-options` React/account flow 在 Rust TUI 默认命令面不暴露。
    #[test]
    fn registry_does_not_expose_rate_limit_options_without_real_runtime() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(registry.lookup("/rate-limit-options"), None);
        assert!(
            !registry
                .complete("/rate")
                .contains(&"rate-limit-options".to_string())
        );
        assert!(
            !registry
                .list()
                .into_iter()
                .any(|info| info.name == "rate-limit-options")
        );
        assert!(
            registry
                .execute("/rate-limit-options", &mut runtime)
                .is_err()
        );
    }

    /// 校验 TS `isHidden:true` 的 heapdump 可直接执行但不出现在列表/补全。
    #[test]
    fn registry_hides_heapdump_like_ts_hidden_command() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(registry.lookup("/heapdump"), Some("heapdump".to_string()));
        assert!(!registry.complete("/heap").contains(&"heapdump".to_string()));
        assert!(
            !registry
                .list()
                .into_iter()
                .any(|info| info.name == "heapdump")
        );

        let action = registry.execute("/heapdump", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "heapdump" && args.is_empty()
        ));
    }

    /// 校验 TS `/terminal-setup` 在原生 CSI-u 终端里隐藏，但仍可直接调用。
    #[test]
    fn registry_hides_terminal_setup_on_native_csiu_terminals_like_ts() {
        let hidden = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: true,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(
            hidden.lookup("/terminal-setup"),
            Some("terminal-setup".to_string())
        );
        assert!(
            !hidden
                .complete("/terminal")
                .contains(&"terminal-setup".to_string())
        );
        assert!(
            !hidden
                .list()
                .into_iter()
                .any(|info| info.name == "terminal-setup")
        );

        let action = hidden.execute("/terminal-setup", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "terminal-setup" && args.is_empty()
        ));
    }

    #[test]
    fn registry_routes_extended_commands_to_host_runtime() {
        let registry = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: true,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: true,
            bridge_visible: true,
            thinkback_visible: true,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();
        for (input, expected_name) in [
            ("/bridge status", "bridge"),
            ("/web-setup web", "remote-setup"),
            ("/session", "session"),
            ("/remote", "session"),
            ("/heapdump", "heapdump"),
            ("/copy hello", "copy"),
            ("/login", "login"),
            ("/terminalSetup", "terminal-setup"),
        ] {
            let action = registry.execute(input, &mut runtime).unwrap();
            assert!(
                matches!(action, SlashAction::RunHostCommand { ref name, .. } if name == expected_name),
                "{input} did not route to host command {expected_name}: {action:?}"
            );
        }
    }

    /// 没有 marketplace/Skill/player runtime 时，旧 Statsig 快照也不能暴露 Thinkback。
    #[test]
    fn registry_gates_thinkback_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        for input in ["/think-back", "/thinkback", "/thinkback-play"] {
            assert_eq!(disabled.lookup(input), None);
            assert!(
                disabled.execute(input, &mut runtime).is_err(),
                "{input} should be gated off by default"
            );
        }
        assert!(
            !disabled
                .complete("/think")
                .contains(&"think-back".to_string())
        );
        assert!(
            !disabled
                .list()
                .into_iter()
                .any(|info| info.name == "think-back")
        );

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: true,
            voice_visible: false,
        });

        for input in ["/think-back", "/thinkback", "/thinkback-play"] {
            assert_eq!(enabled.lookup(input), None);
            assert!(enabled.execute(input, &mut runtime).is_err());
        }
        assert!(
            !enabled
                .complete("/think")
                .iter()
                .any(|name| name.contains("think"))
        );
        assert!(
            !enabled
                .list()
                .into_iter()
                .any(|info| info.name.contains("think"))
        );
    }

    /// 校验 TS 默认 slash registry 不暴露 Rust 早期额外 alias 或 `/history` 命令。
    #[test]
    fn registry_does_not_expose_non_ts_history_or_extra_aliases() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();

        for input in ["/history", "/hist", "/h", "/?", "/q", "/cls"] {
            assert_eq!(registry.lookup(input), None);
            assert!(registry.execute(input, &mut runtime).is_err());
        }

        assert!(!registry.complete("/his").contains(&"history".to_string()));
        assert!(!registry.list().into_iter().any(|info| {
            info.name == "history"
                || info
                    .aliases
                    .iter()
                    .any(|alias| matches!(alias.as_str(), "hist" | "h" | "?" | "q" | "cls"))
        }));
    }

    /// 校验 branch 命令。
    #[test]
    fn registry_runs_branch() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/branch My Fork", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::BranchConversation(Some(ref title)) if title == "My Fork"
        ));
    }

    /// 校验 fork alias 对齐旧 TS branch 命令别名。
    #[test]
    fn registry_runs_fork_alias_as_branch() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/fork", &mut runtime).unwrap();
        assert!(matches!(action, SlashAction::BranchConversation(None)));
    }

    /// 校验 TS `feature('FORK_SUBAGENT')` 开启时 `/fork` 不再作为 `/branch` alias 暴露。
    #[test]
    fn registry_hides_fork_alias_when_fork_subagent_feature_owns_fork() {
        let registry = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: true,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(registry.lookup("/branch"), Some("branch".to_string()));
        assert_eq!(registry.lookup("/fork"), Some("fork".to_string()));
        assert!(!registry.complete("/fo").contains(&"branch".to_string()));
        assert!(
            registry
                .list()
                .into_iter()
                .find(|info| info.name == "branch")
                .is_some_and(|info| !info.aliases.contains(&"fork".to_string()))
        );
        let action = registry
            .execute("/fork audit branch parity", &mut runtime)
            .unwrap();
        assert!(matches!(
            action,
            SlashAction::ForkSubagent(ref directive) if directive == "audit branch parity"
        ));
        let error = registry.execute("/fork", &mut runtime).unwrap_err();
        assert!(matches!(error, super::SlashError::InvalidInput { .. }));
    }

    /// 校验 `/ultrareview` 默认隐藏，只有 TS feature gate 开启时才进入注册表。
    #[test]
    fn registry_gates_ultrareview_like_ts_is_enabled() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/ultrareview"), None);
        assert!(
            !disabled
                .complete("/ultra")
                .contains(&"ultrareview".to_string())
        );
        assert!(disabled.execute("/ultrareview", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: true,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(
            enabled.lookup("/ultrareview 123"),
            Some("ultrareview".to_string())
        );
        assert!(
            enabled
                .complete("/ultra")
                .contains(&"ultrareview".to_string())
        );
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "ultrareview" && !info.description.trim().is_empty())
        );

        let action = enabled.execute("/ultrareview 123", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "ultrareview" && args == &vec!["123".to_string()]
        ));
    }

    /// 校验 TS ant-only slash 命令只在 USER_TYPE=ant 内部环境注册。
    #[test]
    fn registry_gates_ant_only_commands_like_ts_internal_commands() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        for (input, prefix, command) in [
            ("/files", "/fil", "files"),
            ("/tag", "/ta", "tag"),
            ("/version", "/ver", "version"),
        ] {
            assert_eq!(disabled.lookup(input), None);
            assert!(!disabled.complete(prefix).contains(&command.to_string()));
            assert!(!disabled.list().into_iter().any(|info| info.name == command));
            assert!(disabled.execute(input, &mut runtime).is_err());
        }

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: true,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        for (input, prefix, command) in [
            ("/files", "/fil", "files"),
            ("/tag", "/ta", "tag"),
            ("/version", "/ver", "version"),
        ] {
            assert_eq!(enabled.lookup(input), Some(command.to_string()));
            assert!(enabled.complete(prefix).contains(&command.to_string()));
            assert!(enabled.list().into_iter().any(|info| info.name == command));

            let action = enabled.execute(input, &mut runtime).unwrap();
            assert!(matches!(
                action,
                SlashAction::RunHostCommand { ref name, ref args }
                    if name == command && args.is_empty()
            ));
        }
    }

    /// 校验 TS `/voice` 只有 voice mode + OAuth gate 满足时才进入 slash registry。
    #[test]
    fn registry_gates_voice_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(disabled.lookup("/voice"), None);
        assert!(!disabled.complete("/voi").contains(&"voice".to_string()));
        assert!(!disabled.list().into_iter().any(|info| info.name == "voice"));
        assert!(disabled.execute("/voice", &mut runtime).is_err());

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: true,
        });
        assert_eq!(enabled.lookup("/voice"), Some("voice".to_string()));
        assert!(enabled.complete("/voi").contains(&"voice".to_string()));
        assert!(enabled.list().into_iter().any(|info| info.name == "voice"));

        let action = enabled.execute("/voice off", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "voice" && args == &vec!["off".to_string()]
        ));
    }

    /// 校验 TS `/session` 与 `/remote` alias 只有 remote mode 下才进入 slash registry。
    #[test]
    fn registry_gates_session_visibility_like_ts_remote_mode() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        for (input, prefix, command) in [
            ("/session", "/ses", "session"),
            ("/remote", "/rem", "session"),
        ] {
            assert_eq!(disabled.lookup(input), None);
            assert!(!disabled.complete(prefix).contains(&command.to_string()));
            assert!(!disabled.list().into_iter().any(|info| info.name == command));
            assert!(disabled.execute(input, &mut runtime).is_err());
        }

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: true,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(enabled.lookup("/session"), Some("session".to_string()));
        assert_eq!(enabled.lookup("/remote"), Some("session".to_string()));
        assert!(enabled.complete("/ses").contains(&"session".to_string()));
        assert!(enabled.complete("/rem").contains(&"session".to_string()));
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "session")
        );

        let action = enabled.execute("/remote", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "session" && args.is_empty()
        ));
    }

    /// 校验 rename 命令返回结构化重命名动作。
    #[test]
    fn registry_runs_rename() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry
            .execute("/rename My Session", &mut runtime)
            .unwrap();
        assert!(matches!(
            action,
            SlashAction::RenameSession(ref name) if name == "My Session"
        ));
    }

    fn ant_internal_registry() -> SlashRegistry {
        SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            user_type_ant: true,
            ..SlashFeatureSnapshot::default()
        })
    }

    /// 校验 TS internal-only prompt commands 默认 external build 不进入 slash registry。
    #[test]
    fn registry_gates_internal_prompt_commands_like_ts_external_build() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();

        for input in ["/commit", "/commit-push-pr", "/init-verifiers"] {
            assert_eq!(registry.lookup(input), None);
            assert!(registry.execute(input, &mut runtime).is_err());
        }

        for command in ["commit", "commit-push-pr", "init-verifiers"] {
            assert!(
                !registry.list().into_iter().any(|info| info.name == command),
                "external registry leaked TS internal-only slash command: {command}"
            );
        }
    }

    /// 校验 ant/internal 快照下 commit 命令仍由宿主执行 prompt-command FC renderer。
    #[test]
    fn registry_runs_commit() {
        let registry = ant_internal_registry();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/commit", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "commit" && args.is_empty()
        ));
    }

    /// 校验 ant/internal 快照下 commit-push-pr 命令仍由宿主执行 prompt-command FC renderer。
    #[test]
    fn registry_runs_commit_push_pr() {
        let registry = ant_internal_registry();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry
            .execute("/commit-push-pr include test plan", &mut runtime)
            .unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "commit-push-pr"
                    && args == &vec!["include".to_string(), "test".to_string(), "plan".to_string()]
        ));
    }

    /// 校验 ant/internal 快照下 init-verifiers 命令仍由宿主执行 prompt-command FC renderer。
    #[test]
    fn registry_runs_init_verifiers() {
        let registry = ant_internal_registry();
        let mut runtime = SlashRuntime::snapshot();
        let action = registry
            .execute("/init-verifiers cli verifier", &mut runtime)
            .unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "init-verifiers"
                    && args == &vec!["cli".to_string(), "verifier".to_string()]
        ));
    }

    /// 校验 keybindings 命令。
    #[test]
    fn registry_runs_keybindings() {
        let registry = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: true,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: true,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: true,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();
        let action = registry.execute("/keybindings", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "keybindings" && args.is_empty()
        ));
    }

    /// 校验 TS `/keybindings` 在 customization gate 未启用时不进入 getCommands/slash registry。
    #[test]
    fn registry_gates_keybindings_visibility_like_ts() {
        let disabled = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        for (input, prefix) in [("/keybindings", "/key"), ("/keybind", "/keyb")] {
            assert_eq!(disabled.lookup(input), None);
            assert!(
                !disabled
                    .complete(prefix)
                    .contains(&"keybindings".to_string())
            );
            assert!(
                !disabled
                    .list()
                    .into_iter()
                    .any(|info| info.name == "keybindings")
            );
            assert!(disabled.execute(input, &mut runtime).is_err());
        }

        let enabled = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: false,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: true,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: false,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(
            enabled.lookup("/keybindings"),
            Some("keybindings".to_string())
        );
        assert_eq!(enabled.lookup("/keybind"), Some("keybindings".to_string()));
        assert!(
            enabled
                .complete("/keyb")
                .contains(&"keybindings".to_string())
        );
        assert!(
            enabled
                .list()
                .into_iter()
                .any(|info| info.name == "keybindings")
        );
    }

    /// 校验 IDE 命令已进入 slash 注册表。
    #[test]
    fn registry_registers_ide() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(registry.lookup("/ide"), Some("ide".to_string()));
        assert!(registry.complete("/id").contains(&"ide".to_string()));
        let action = registry.execute("/ide", &mut runtime).unwrap();

        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "ide" && args.is_empty()
        ));
    }

    /// 校验 `/agents` 返回结构化动作，由 TUI/CLI 上层加载真实 agent definitions。
    #[test]
    fn registry_runs_agents_as_open_agents_action_like_ts() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(registry.lookup("/agents"), Some("agents".to_string()));
        let action = registry.execute("/agents", &mut runtime).unwrap();

        assert!(matches!(action, SlashAction::OpenAgents));
    }

    /// 校验已迁移 CLI renderer 的 slash 命令由宿主执行，避免 registry 返回占位成功文本。
    #[test]
    fn registry_routes_host_runtime_commands_without_placeholder_text() {
        let registry = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: true,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: false,
            advisor_visible: true,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: true,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: true,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: true,
            voice_visible: false,
        });
        let mut runtime = SlashRuntime::snapshot();

        for (input, expected_name, expected_args) in [
            ("/doctor", "doctor", Vec::<String>::new()),
            (
                "/simplify src/main.rs",
                "simplify",
                vec!["src/main.rs".into()],
            ),
            (
                "/doctor --assist MCP fails",
                "doctor",
                vec![
                    "--assist".to_string(),
                    "MCP".to_string(),
                    "fails".to_string(),
                ],
            ),
            (
                "/doctor --prompt-audit",
                "doctor",
                vec!["--prompt-audit".to_string()],
            ),
            (
                "/debug hook failure",
                "debug",
                vec!["hook".to_string(), "failure".to_string()],
            ),
            (
                "/stuck worker slow --session selected-1",
                "stuck",
                vec![
                    "worker".to_string(),
                    "slow".to_string(),
                    "--session".to_string(),
                    "selected-1".to_string(),
                ],
            ),
            ("/mcp", "mcp", Vec::<String>::new()),
            ("/ide status", "ide", vec!["status".to_string()]),
            (
                "/compact summarize briefly",
                "compact",
                vec!["summarize".to_string(), "briefly".to_string()],
            ),
            ("/cost", "cost", Vec::<String>::new()),
            ("/usage", "usage", Vec::<String>::new()),
            ("/stats", "stats", Vec::<String>::new()),
            ("/status", "status", Vec::<String>::new()),
            ("/diff", "diff", Vec::<String>::new()),
            ("/diff stats", "diff", vec!["stats".to_string()]),
            ("/context", "context", Vec::<String>::new()),
            ("/permissions", "permissions", Vec::<String>::new()),
            ("/hooks", "hooks", Vec::<String>::new()),
            ("/skills", "skills", Vec::<String>::new()),
            (
                "/commit staged changes",
                "commit",
                vec!["staged".to_string(), "changes".to_string()],
            ),
            ("/logout", "logout", Vec::<String>::new()),
            ("/upgrade", "upgrade", Vec::<String>::new()),
            ("/feedback report", "feedback", vec!["report".to_string()]),
            ("/desktop open", "desktop", vec!["open".to_string()]),
            ("/stickers random", "stickers", vec!["random".to_string()]),
            ("/plan off", "plan", vec!["off".to_string()]),
            ("/memory", "memory", Vec::<String>::new()),
            ("/memory list", "memory", vec!["list".to_string()]),
            (
                "/memory validate POEMAI.md",
                "memory",
                vec!["validate".to_string(), "POEMAI.md".to_string()],
            ),
            ("/tasks", "tasks", Vec::<String>::new()),
            ("/tasks list", "tasks", vec!["list".to_string()]),
            (
                "/tasks create t1 smoke test",
                "tasks",
                vec![
                    "create".to_string(),
                    "t1".to_string(),
                    "smoke".to_string(),
                    "test".to_string(),
                ],
            ),
            ("/keybindings", "keybindings", Vec::<String>::new()),
            ("/advisor opus", "advisor", vec!["opus".to_string()]),
            (
                "/sandbox exclude npm run test:*",
                "sandbox",
                vec![
                    "exclude".to_string(),
                    "npm".to_string(),
                    "run".to_string(),
                    "test:*".to_string(),
                ],
            ),
        ] {
            let action = registry.execute(input, &mut runtime).unwrap();
            assert!(matches!(
                action,
                SlashAction::RunHostCommand { ref name, ref args }
                    if name == expected_name && args == &expected_args
            ));
        }
    }

    /// 校验旧版外部 `COMMANDS()` 中已经迁移到 Rust CLI renderer 的命令不会从 slash 面漏掉。
    #[test]
    fn registry_exposes_migrated_legacy_external_command_surface() {
        let registry = SlashRegistry::with_builtin();

        for command in [
            "add-dir",
            "insights",
            "release-notes",
            "reload-plugins",
            "rewind",
            "sandbox",
            "security-review",
        ] {
            assert_eq!(
                registry.lookup(&format!("/{command}")),
                Some(command.to_string()),
                "migrated legacy command missing from slash registry: {command}"
            );
        }

        let gated = SlashRegistry::with_builtin_features(SlashFeatureSnapshot {
            fork_subagent: false,
            ultrareview_enabled: false,
            user_type_ant: false,
            fast_visible: true,
            compact_visible: true,
            doctor_visible: true,
            login_visible: true,
            logout_visible: true,
            install_github_app_visible: true,
            feedback_visible: true,
            upgrade_visible: true,
            privacy_settings_visible: false,
            extra_usage_visible: true,
            advisor_visible: true,
            desktop_visible: true,
            sandbox_hidden: false,
            brief_visible: false,
            terminal_setup_hidden: false,
            session_visible: false,
            keybindings_visible: false,
            passes_visible: false,
            cost_visible: true,
            remote_env_visible: true,
            web_setup_visible: false,
            bridge_visible: false,
            thinkback_visible: false,
            voice_visible: false,
        });
        assert_eq!(
            gated.lookup("/remote-env"),
            Some("remote-env".to_string()),
            "migrated gated legacy command missing from slash registry: remote-env"
        );
        assert_eq!(
            gated.lookup("/extra-usage"),
            Some("extra-usage".to_string()),
            "migrated gated legacy command missing from slash registry: extra-usage"
        );

        for (alias, target) in [
            ("settings", "config"),
            ("allowed-tools", "permissions"),
            ("continue", "resume"),
            ("checkpoint", "rewind"),
            ("bashes", "tasks"),
            ("app", "desktop"),
            ("bug", "feedback"),
            ("sandbox-toggle", "sandbox"),
        ] {
            assert_eq!(
                registry.lookup(&format!("/{alias}")),
                Some(target.to_string()),
                "legacy alias missing from slash registry: {alias}"
            );
        }
    }

    /// 校验未知命令返回 NotFound。
    #[test]
    fn unknown_command_returns_not_found() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert!(registry.execute("/nonexistent", &mut runtime).is_err());
    }

    #[test]
    fn registry_supports_reward_as_a_rewind_compatibility_command() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();

        assert_eq!(registry.lookup("/reward"), Some("reward".to_string()));
        assert!(registry.complete("/rew").contains(&"rewind".to_string()));
        assert!(registry.complete("/rew").contains(&"reward".to_string()));

        let action = registry.execute("/reward", &mut runtime).unwrap();
        assert!(matches!(
            action,
            SlashAction::RunHostCommand { ref name, ref args }
                if name == "reward" && args.is_empty()
        ));
    }

    #[test]
    fn import_routes_verified_bundle_path_to_host() {
        let registry = SlashRegistry::with_builtin();
        let mut runtime = SlashRuntime::snapshot();
        assert_eq!(
            registry
                .execute("/import exports/session.json", &mut runtime)
                .unwrap(),
            SlashAction::ImportSession("exports/session.json".to_string())
        );
        assert!(registry.execute("/import", &mut runtime).is_err());
        assert!(
            registry
                .execute("/import one.json two.json", &mut runtime)
                .is_err()
        );
    }
}
