//! PoemAI CLI 入口与子命令模型。
//!
//! 本 crate 用标准库实现可测试的命令解析、doctor、config、mcp、plugin 和 session 输出边界。

pub mod add_dir;
pub mod advisor;
pub mod agent_authoring;
pub mod agent_board_mcp;
pub mod agent_runtime;
pub mod agent_worktree;
pub mod agents;
pub mod args;
pub mod auth;
pub mod branch;
pub mod bridge;
pub mod bridge_kick;
pub mod browser;
pub mod btw;
pub mod buddy;
pub mod chrome;
pub mod clear;
pub mod cli_accounting;
pub mod color;
pub mod command;
pub mod command_kernel;
pub mod commit;
pub mod compact;
pub mod compound_ai_config; // 新增：Compound AI配置加载
pub mod config;
mod config_assist;
pub mod context;
pub mod context_state;
pub mod copy;
pub mod cost;
pub mod cross_session_transport;
pub mod debug;
pub mod desktop;
mod diagnostic_assist;
pub mod diff;
pub mod doctor;
pub mod editor;
pub mod effort;
pub mod error;
pub mod exit;
pub mod export;
pub mod extra_usage;
pub mod fast;
pub mod feedback;
pub mod files;
pub mod goal;
pub mod heapdump;
pub mod hook_commands;
pub mod hooks;
pub mod ide;
pub mod ide_diff_runtime;
pub mod ide_runtime;
pub mod init;
pub mod init_verifiers;
pub mod insights;
pub mod install;
pub mod install_github_app;
pub mod install_slack_app;
pub mod integration;
pub mod issue;
pub mod keybindings;
pub mod mcp;
mod mcp_oauth_broker;
pub mod mcp_runtime_controller;
pub mod mcp_workspace_registry;
pub mod memory;
pub mod memos_fusion_storage;
pub mod memos_graph_add_runtime;
pub mod memos_local_services;
pub mod memos_multimodal_fine_runtime;
pub mod memos_multimodal_pipeline;
pub mod memos_openai_runtime;
pub mod memos_os_runtime;
pub mod memos_preference_storage;
pub mod memos_reader_factory;
pub mod memos_reader_runtime;
pub mod memos_reader_storage;
pub mod memos_redis_scheduler;
pub mod memos_scheduler_api;
pub mod memos_scheduler_runtime;
pub mod memos_structure_runtime;
pub mod memos_structure_storage;
pub mod memos_tool_trajectory_runtime;
pub mod mobile;
pub mod model;
mod model_agent_hook;
mod model_hook_runtime;
pub mod oauth;
pub mod output_style;
pub mod passes;
pub mod permission_browser;
pub mod permission_preset_commands;
pub mod permission_updates;
pub mod permissions;
pub mod plan;
pub mod plugin;
mod plugin_command_activation;
pub mod plugin_command_binding;
pub mod plugin_commands;
mod plugin_group_transaction;
pub mod plugin_legacy_repair;
pub(crate) mod plugin_repair_archive;
pub(crate) mod plugin_repair_fence;
mod plugin_tools;
pub mod pr_comments;
pub mod privacy_settings;
mod prompt_operation;
pub mod prompt_protocol;
pub mod rate_limit_options;
pub mod release_notes;
pub mod reload_plugins;
pub mod remote_env;
mod remote_policy;
pub mod rename;
pub mod repl_run;
pub mod resume;
pub mod review;
pub mod rewind;
pub mod runtime;
pub mod runtime_isolated;
pub mod sandbox_permissions;
pub mod sandbox_toggle;
pub mod security_review;
pub mod session;
pub mod session_agent_state;
pub mod session_reference;
pub mod settings_path;
pub mod share;
pub mod simplify;
mod skill_source_guard;
pub mod skills;
pub mod startup_language;
pub mod stats;
pub mod status;
pub mod statusline;
pub mod stickers;
pub mod subagent_transcript;
pub mod summary;
pub mod tag;
pub mod tasks;
pub mod teleport;
pub mod terminal_notifier;
pub mod terminal_setup;
pub mod theme;
pub mod tui_app;
pub mod typed_plan_runtime;
pub mod ui_render;
pub mod ultrareview;
pub mod upgrade;
pub mod usage;
pub mod version;
pub mod vim;
pub mod voice;
pub mod workspace_trust;

pub use args::{CliArgs, parse_cli_args};
pub use command::{
    CliCommand, CliContext, CliOutput, CliRuntimeOptions, run_cli, run_cli_with_runtime_options,
};
pub use error::CliError;
pub use runtime::{execute_from_env, execute_from_env_with_remote_cancellation, execute_from_iter};

#[cfg(test)]
/// 测试用当前工作目录 RAII 守卫。
///
/// 进程 cwd 是全局单例：任何直接调用 `set_current_dir` 后手动恢复的测试，
/// 一旦在恢复前 panic 或断言失败，就会永久泄漏 cwd，导致后续所有依赖
/// 相对路径（如 `CliContext::snapshot()` 的 `PathBuf::from(".")`）的测试全部失败。
/// 本守卫在 Drop 时无条件恢复，包括 panic unwind 路径。
pub(crate) struct TestCurrentDirGuard {
    /// 进入前的当前工作目录。
    original: std::path::PathBuf,
}

#[cfg(test)]
impl TestCurrentDirGuard {
    /// 切换到 `path` 并记录原目录。
    pub(crate) fn enter(path: &std::path::Path) -> Self {
        let original = std::env::current_dir().expect("测试进入前必须能读取当前工作目录");
        std::env::set_current_dir(path)
            .unwrap_or_else(|error| panic!("无法切换到测试目录 {}: {error}", path.display()));
        Self { original }
    }
}

#[cfg(test)]
impl Drop for TestCurrentDirGuard {
    fn drop(&mut self) {
        // Drop 可能运行在 panic unwind 中，此时再次 panic 会直接 abort 并掩盖
        // 原始失败原因，因此恢复失败时回退到 crate 源码目录而不是 unwrap。
        if std::env::set_current_dir(&self.original).is_err() {
            let _ = std::env::set_current_dir(env!("CARGO_MANIFEST_DIR"));
        }
    }
}

/// 测试进程级隔离：在任何测试运行之前，把用户目录指到一个临时目录。
///
/// 很多测试会写“用户级设置”（`~/.poem/settings.json`），而路径是在运行时从
/// `POEM_CONFIG_DIR`/`USERPROFILE`/`HOME` 解析的。逐个测试隔离既漏又守不住新增的测试，
/// 所以在进程启动时统一指走，真实配置从一开始就不在这个测试进程的视野里。
/// 需要自己设置这些变量的测试（如 `IsolatedUserHome`）会覆盖并在结束时恢复到这里的值。
#[cfg(test)]
mod test_process_isolation {
    /// 进程是否还活着。判断不了时按“还活着”处理，宁可留下残留目录也不删别人正在用的目录。
    pub(super) fn process_is_alive(pid: u32) -> bool {
        if pid == std::process::id() {
            return true;
        }
        if cfg!(windows) {
            std::process::Command::new("tasklist")
                .args(["/FI", &format!("PID eq {pid}"), "/NH"])
                .output()
                .map(|output| String::from_utf8_lossy(&output.stdout).contains(&pid.to_string()))
                .unwrap_or(true)
        } else {
            std::path::Path::new(&format!("/proc/{pid}")).exists()
                || !std::path::Path::new("/proc/self").exists()
        }
    }

    #[ctor::ctor]
    fn isolate_user_home_for_all_tests() {
        // 已迁移到语言系统的文案，`en` 版本逐字保持了迁移前的英文原文，而大量既有测试断言的就是这些英文。
        // 进程默认语言没设置时会回退到中文，所以测试进程统一固定为英文：既不改任何一条既有断言，
        // 又让“默认语言输出不变”这个迁移承诺可以被测试真正验证。需要验证中文的测试用 `scoped_language` 自己切换。
        poem_i18n::set_language(poem_i18n::Locale::En);
        let original_temp = std::env::temp_dir();
        let root = original_temp.join(format!("poem-test-home-{}", std::process::id()));
        let config_home = root.join(".poem");
        // 临时目录也放进隔离家目录：工作区设置发现是从测试目录一路向上找 `.poem`，
        // 只有临时目录位于 `USERPROFILE` 之下，查找才会在隔离家目录停住，
        // 而不会越过去读到（甚至写到）真实的 ~/.poem。
        let temp_root = root.join("tmp");
        let _ = std::fs::create_dir_all(&config_home);
        let _ = std::fs::create_dir_all(&temp_root);
        // SAFETY: 在 main 之前、单线程阶段执行，此时没有其它线程读写环境变量。
        unsafe {
            std::env::set_var("POEM_CONFIG_DIR", &config_home);
            std::env::set_var("CLAUDE_CONFIG_DIR", &config_home);
            std::env::set_var("USERPROFILE", &root);
            std::env::set_var("HOME", &root);
            std::env::set_var("APPDATA", &root);
            std::env::set_var("LOCALAPPDATA", &root);
            std::env::set_var("XDG_CONFIG_HOME", &root);
            std::env::set_var("TMP", &temp_root);
            std::env::set_var("TEMP", &temp_root);
            std::env::set_var("TMPDIR", &temp_root);
        }
        // 清理早先测试进程遗留的临时家目录（进程号已不存在的才会留下）。
        if let Ok(entries) = std::fs::read_dir(&original_temp) {
            let me = format!("poem-test-home-{}", std::process::id());
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("poem-test-home-") && name != me {
                    // 只清理进程已经退出的残留；还活着的另一个测试进程正在使用它的目录，
                    // 删掉会让对方的临时文件突然消失（同时跑两个测试进程时会出现假失败）。
                    let owner_alive = name
                        .rsplit('-')
                        .next()
                        .and_then(|pid| pid.parse::<u32>().ok())
                        .is_some_and(process_is_alive);
                    if !owner_alive {
                        let _ = std::fs::remove_dir_all(entry.path());
                    }
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_env {
    use std::ffi::{OsStr, OsString};
    use std::sync::{Mutex, MutexGuard, OnceLock};

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    pub(crate) fn lock() -> MutexGuard<'static, ()> {
        ENV_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) struct EnvVarGuard {
        previous: Vec<(&'static str, Option<OsString>)>,
        // Keep the process-environment lock for the entire guard lifetime.  Environment
        // 变量是进程全局的，因此不持有锁进行恢复仍会让其他测试观察到一半恢复的配置目录。
        _lock: MutexGuard<'static, ()>,
    }

    impl EnvVarGuard {
        pub(crate) fn set(key: &'static str, value: impl AsRef<OsStr>) -> Self {
            Self::set_many([(key, value.as_ref().to_os_string())])
        }

        /// 在持有环境锁期间移除这些变量，释放时恢复。
        ///
        /// 进程级隔离会把 `POEM_CONFIG_DIR` 等指到临时目录；要验证“没有配置目录”
        /// 这类分支的测试必须显式移除，而不是依赖进程环境里恰好没有。
        pub(crate) fn unset_many(keys: &[&'static str]) -> Self {
            let lock = lock();
            let previous = keys
                .iter()
                .map(|key| {
                    let old = std::env::var_os(key);
                    unsafe { std::env::remove_var(key) };
                    (*key, old)
                })
                .collect();
            Self {
                previous,
                _lock: lock,
            }
        }

        pub(crate) fn set_many<I, V>(values: I) -> Self
        where
            I: IntoIterator<Item = (&'static str, V)>,
            V: AsRef<OsStr>,
        {
            let lock = lock();
            let previous = values
                .into_iter()
                .map(|(key, value)| {
                    let old = std::env::var_os(key);
                    unsafe { std::env::set_var(key, value) };
                    (key, old)
                })
                .collect();
            Self {
                previous,
                _lock: lock,
            }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            for (key, previous) in self.previous.drain(..).rev() {
                if let Some(previous) = previous {
                    unsafe { std::env::set_var(key, previous) };
                } else {
                    unsafe { std::env::remove_var(key) };
                }
            }
        }
    }

    /// 隔离的用户目录：`POEM_CONFIG_DIR`、`USERPROFILE`、`HOME` 都指到临时目录。
    ///
    /// 会写用户级设置的测试用它，避免碰到真实的 `~/.poem`。持有进程级环境锁直到释放。
    pub(crate) struct IsolatedUserHome {
        pub(crate) root: tempfile::TempDir,
        pub(crate) config_home: std::path::PathBuf,
        _env: EnvVarGuard,
    }

    impl IsolatedUserHome {
        pub(crate) fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let config_home = root.path().join(".poem");
            std::fs::create_dir_all(&config_home).unwrap();
            // CLAUDE_CONFIG_DIR 也要设成同一个目录：既屏蔽外部值，又让 guard 释放时恢复它。
            let env = EnvVarGuard::set_many([
                ("POEM_CONFIG_DIR", config_home.as_os_str().to_os_string()),
                ("CLAUDE_CONFIG_DIR", config_home.as_os_str().to_os_string()),
                ("USERPROFILE", root.path().as_os_str().to_os_string()),
                ("HOME", root.path().as_os_str().to_os_string()),
            ]);
            Self {
                root,
                config_home,
                _env: env,
            }
        }

        pub(crate) fn user_settings(&self) -> std::path::PathBuf {
            self.config_home.join("settings.json")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CliCommand, CliContext, CliRuntimeOptions, run_cli, run_cli_with_runtime_options};
    use crate::CliError;
    use crate::args::{is_disabled_legacy_stub_command, is_ts_hidden_disabled_slash_stub_command};
    use crate::teleport;
    use crate::test_env;
    use crate::ultrareview::{
        UltrareviewRemoteSessionLikeTs, UltrareviewTeleportRequestPlanLikeTs,
        UltrareviewTeleportRuntimeLikeTs,
    };
    use poem_task::{
        RemoteAgentMetadataStore, TaskKind, TaskManager, TaskOutputDiskStore, TaskStatus,
    };
    use std::sync::Mutex;

    #[test]
    fn cloned_cli_context_shares_persistent_mcp_runtime() {
        let context = CliContext::snapshot();
        let cloned = context.clone();
        assert!(std::sync::Arc::ptr_eq(
            &context.mcp_runtime,
            &cloned.mcp_runtime
        ));
    }
    use std::time::{SystemTime, UNIX_EPOCH};
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// 校验 doctor 命令输出稳定。
    #[test]
    fn doctor_command_renders_status() {
        let mut context = CliContext::snapshot();
        let output = run_cli(CliCommand::Doctor, &mut context).unwrap();
        assert!(output.stdout.contains("PoemAI doctor"));
        assert_eq!(output.code, 0);
    }

    /// 校验 config set 没有可写配置路径时不伪写入内存配置。
    #[test]
    fn config_set_fails_closed_without_writable_config_path() {
        let _env = test_env::lock();
        // 其它测试可能设置 POEM_CONFIG_DIR，导致误写入用户 settings。
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
            std::env::remove_var("CLAUDE_CONFIG_DIR");
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let mut context = CliContext::snapshot()
            .with_workspace_root(std::env::temp_dir().join(format!("poem-cli-config-set-{nonce}")));
        context.runtime_config.loaded_files.clear();
        context.runtime_config.settings_sources.clear();
        context.runtime_config.setting_source_filter = Some(vec![]);
        context.runtime_config_overrides.setting_sources = Some(vec![]);
        let before = context.config.get("model").cloned();
        let error = run_cli(
            CliCommand::ConfigSet {
                key: "model".to_string(),
                value: "poem-mock".to_string(),
                source: None,
            },
            &mut context,
        )
        .unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
        assert_eq!(context.config.get("model").cloned(), before);
    }

    /// 校验 config reset 顶层 CLI 接线不会在无可写路径时伪写入内存配置。
    #[test]
    fn config_reset_fails_closed_without_writable_config_path() {
        let _env = test_env::lock();
        unsafe {
            std::env::remove_var("POEM_CONFIG_DIR");
            std::env::remove_var("CLAUDE_CONFIG_DIR");
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let mut context = CliContext::snapshot().with_workspace_root(
            std::env::temp_dir().join(format!("poem-cli-config-reset-{nonce}")),
        );
        context.runtime_config.loaded_files.clear();
        context.runtime_config.settings_sources.clear();
        context.runtime_config.setting_source_filter = Some(vec![]);
        context.runtime_config_overrides.setting_sources = Some(vec![]);
        context
            .config
            .insert("language".to_string(), "en".to_string());
        let error = run_cli(
            CliCommand::ConfigReset {
                key: "language".to_string(),
                source: None,
            },
            &mut context,
        )
        .unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
        assert_eq!(
            context.config.get("language").map(String::as_str),
            Some("en")
        );
    }

    /// 校验未知命令解析失败。
    #[test]
    fn unknown_args_fail() {
        assert!(super::parse_cli_args(["poem", "bad"]).is_err());
    }

    /// 校验无参数启动对齐旧 TS 入口：进入交互式 TUI，而不是显示 help。
    #[test]
    fn no_args_selects_interactive_like_legacy_ts() {
        let parsed = super::parse_cli_args(["poem"]).unwrap();
        assert!(matches!(parsed.command, CliCommand::Interactive));
        assert!(!parsed.auto_connect_ide_flag);
        assert!(!parsed.agent_teams_flag);
        assert!(!parsed.debug_mode);
    }

    #[test]
    fn runtime_config_mcp_servers_create_default_manager_without_connecting() {
        let mut runtime_config = poem_config::ResolvedConfig::default();
        runtime_config.project.mcp_servers.insert(
            "docs".to_string(),
            poem_config::McpServerConfig {
                transport: Some("stdio".to_string()),
                command: Some("node".to_string()),
                args: vec!["server.js".to_string()],
                env: std::collections::BTreeMap::from([(
                    "TOKEN".to_string(),
                    "secret".to_string(),
                )]),
                ..Default::default()
            },
        );
        runtime_config.project.mcp_servers.insert(
            "disabled".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some("https://mcp.example/mcp".to_string()),
                disabled: true,
                ..Default::default()
            },
        );

        let context = CliContext::from_runtime_config(runtime_config);
        let manager = context
            .mcp_server_manager
            .as_ref()
            .expect("manager from mcpServers")
            .lock()
            .unwrap();

        assert_eq!(manager.len(), 1);
        let server = manager.get_server("docs").unwrap();
        assert_eq!(server.config.transport, "stdio");
        assert_eq!(server.config.command.as_deref(), Some("node"));
        assert_eq!(server.config.args, vec!["server.js"]);
        assert_eq!(
            server.config.env.get("TOKEN").map(String::as_str),
            Some("secret")
        );
        assert_eq!(server.state, poem_mcp::ServerState::Disconnected);
        assert!(manager.get_server("disabled").is_none());
    }

    /// 校验显式 help 仍然只走帮助命令。
    #[test]
    fn explicit_help_still_selects_help() {
        assert!(matches!(
            super::parse_cli_args(["poem", "--help"]).unwrap().command,
            CliCommand::Help
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "-h"]).unwrap().command,
            CliCommand::Help
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "help"]).unwrap().command,
            CliCommand::Help
        ));
    }

    /// 校验旧版顶层 --ide flag 会启动交互式模式并标记 IDE 自动连接。
    #[test]
    fn ide_flag_selects_interactive_auto_connect() {
        let defaulted = super::parse_cli_args(["poem", "--ide"]).unwrap();
        assert!(matches!(defaulted.command, CliCommand::Interactive));
        assert!(defaulted.auto_connect_ide_flag);

        let before_command = super::parse_cli_args(["poem", "--ide", "interactive"]).unwrap();
        assert!(matches!(before_command.command, CliCommand::Interactive));
        assert!(before_command.auto_connect_ide_flag);

        let after_command = super::parse_cli_args(["poem", "interactive", "--ide"]).unwrap();
        assert!(matches!(after_command.command, CliCommand::Interactive));
        assert!(after_command.auto_connect_ide_flag);
    }

    /// 未编译 Kairos 产品模块时不注册伪 assistant 命令。
    #[test]
    fn assistant_command_is_not_registered_without_product_runtime() {
        let error = super::parse_cli_args(["poem", "assistant"]).unwrap_err();
        assert!(error.to_string().contains("assistant"));
    }

    /// 校验 Chrome MCP 旧入口解析为二进制桥接入口。
    #[test]
    fn chrome_mcp_entry_is_real_binary_entry() {
        let parsed = super::parse_cli_args(["poem", "--poem-in-chrome-mcp"]).unwrap();
        assert!(matches!(parsed.command, CliCommand::PoemInChromeMcp));
        let mut context = CliContext::snapshot();
        let output = run_cli(parsed.command, &mut context).unwrap();
        assert!(output.stdout.contains("poem-in-chrome-mcp: stdio-entry"));
    }

    /// 校验旧版 bootstrap 快路径在库层解析中也可审计。
    #[test]
    fn bootstrap_fast_path_entries_are_structured_commands() {
        let chrome_native = super::parse_cli_args(["poem", "--chrome-native-host"]).unwrap();
        assert!(matches!(
            chrome_native.command,
            CliCommand::ChromeNativeHost
        ));
        let mut context = CliContext::snapshot();
        let output = run_cli(chrome_native.command, &mut context).unwrap();
        assert!(output.stdout.contains("chrome-native-host: stdio-entry"));
        assert!(output.stdout.contains("run_chrome_native_host_frame_loop"));

        assert!(matches!(
            super::parse_cli_args(["poem", "upgrade"]).unwrap().command,
            CliCommand::Upgrade
        ));
        assert!(super::parse_cli_args(["poem", "update"]).is_err());
        assert!(super::parse_cli_args(["poem", "--update"]).is_err());
        assert!(super::parse_cli_args(["poem", "--upgrade"]).is_err());
    }

    /// 校验 query prompt 收集不会把 TS variadic --mcp-config 配置值混入用户输入。
    #[test]
    fn query_prompt_skips_variadic_mcp_config_values() {
        let parsed = super::parse_cli_args([
            "poem",
            "query",
            "inspect",
            "--mcp-config",
            r#"{"mcpServers":{"a":{"type":"stdio","command":"node"}}}"#,
            "D:/tmp/mcp.json",
            "--model",
            "sonnet",
            "repo",
        ])
        .unwrap();
        assert!(matches!(
            parsed.command,
            CliCommand::Query { ref prompt, .. } if prompt == "inspect repo"
        ));
    }

    /// 校验 query prompt 收集不会把 TS variadic tool permission flags 混入用户输入。
    #[test]
    fn query_prompt_skips_variadic_tool_permission_values() {
        let parsed = super::parse_cli_args([
            "poem",
            "query",
            "inspect",
            "--allowedTools",
            "Read(src/**),Bash(git status:*)",
            "Agent(worker,reviewer)",
            "--disallowed-tools",
            "Edit(secret/**)",
            "--add-dir",
            "D:/repo/extra",
            "../shared",
            "--model",
            "sonnet",
            "repo",
        ])
        .unwrap();
        assert!(matches!(
            parsed.command,
            CliCommand::Query { ref prompt, .. } if prompt == "inspect repo"
        ));
    }

    /// 校验 query prompt 收集不会把 TS --settings JSON/path 值混入用户输入。
    #[test]
    fn query_prompt_skips_settings_value() {
        let parsed = super::parse_cli_args([
            "poem",
            "query",
            "inspect",
            "--settings",
            r#"{"model":"sonnet","permissions":{"defaultMode":"plan"}}"#,
            "--model",
            "haiku",
            "repo",
        ])
        .unwrap();
        assert!(matches!(
            parsed.command,
            CliCommand::Query { ref prompt, .. } if prompt == "inspect repo"
        ));
    }

    /// 校验 query prompt 收集不会把 TS --setting-sources 值混入用户输入。
    #[test]
    fn query_prompt_skips_setting_sources_value() {
        let parsed = super::parse_cli_args([
            "poem",
            "query",
            "inspect",
            "--setting-sources",
            "project,local",
            "--model",
            "haiku",
            "repo",
        ])
        .unwrap();
        assert!(matches!(
            parsed.command,
            CliCommand::Query { ref prompt, .. } if prompt == "inspect repo"
        ));
    }

    /// 校验 login/logout/auth 已经迁移为真实命令。
    #[test]
    fn auth_commands_are_real_commands() {
        assert!(matches!(
            super::parse_cli_args([
                "poem",
                "login",
                "--api-key",
                "sk-1234567890",
                "--base-url",
                "https://api.example.test",
                "--provider",
                "test"
            ])
            .unwrap()
            .command,
            CliCommand::Login {
                ref api_key,
                ref base_url,
                ref provider,
                inference_only: _,
                manual: _,
                login_hint: _,
            } if api_key == "sk-1234567890"
                && base_url.as_deref() == Some("https://api.example.test")
                && provider.as_deref() == Some("test")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "logout"]).unwrap().command,
            CliCommand::Logout
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "auth"]).unwrap().command,
            CliCommand::AuthStatus
        ));
    }

    /// 校验已迁移的旧版高频命令不再进入 pending catalog。
    #[test]
    fn migrated_legacy_commands_are_real_commands() {
        assert!(matches!(
            super::parse_cli_args(["poem", "status"]).unwrap().command,
            CliCommand::Status
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "permissions"])
                .unwrap()
                .command,
            CliCommand::Permissions
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "usage"]).unwrap().command,
            CliCommand::Usage
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "memory"]).unwrap().command,
            CliCommand::MemoryList
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "skills", "list"])
                .unwrap()
                .command,
            CliCommand::SkillsList
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "tasks"]).unwrap().command,
            CliCommand::TasksList
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "tasks", "create", "task-a", "Demo task"])
                .unwrap()
                .command,
            CliCommand::TasksCreate { ref id, ref title } if id == "task-a" && title == "Demo task"
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "tasks", "stop", "task-a"])
                .unwrap()
                .command,
            CliCommand::TasksStop { ref id } if id == "task-a"
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "mcp", "tools"])
                .unwrap()
                .command,
            CliCommand::McpTools
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "mcp", "resources"])
                .unwrap()
                .command,
            CliCommand::McpResources
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "mcp", "read", "poemai://status", "docs"])
                .unwrap()
                .command,
            CliCommand::McpRead { ref uri, ref server }
                if uri == "poemai://status" && server.as_deref() == Some("docs")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "mcp", "prompts"])
                .unwrap()
                .command,
            CliCommand::McpPrompts
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "mcp", "prompt", "review", r#"{"file":"src/lib.rs"}"#])
                .unwrap()
                .command,
            CliCommand::McpPrompt { ref name, ref arguments_json }
                if name == "review" && arguments_json == r#"{"file":"src/lib.rs"}"#
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "mcp", "call", "echo", r#"{"value":"ok"}"#])
                .unwrap()
                .command,
            CliCommand::McpCall { ref name, ref input_json }
                if name == "echo" && input_json == r#"{"value":"ok"}"#
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "resume", "session-a"])
                .unwrap()
                .command,
            CliCommand::SessionResume { ref id } if id == "session-a"
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "continue", "session-a"])
                .unwrap()
                .command,
            CliCommand::SessionResume { ref id } if id == "session-a"
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "teleport", "reconnect"])
                .unwrap()
                .command,
            CliCommand::Teleport { ref action } if action.as_deref() == Some("reconnect")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "bridge", "reconnect"])
                .unwrap()
                .command,
            CliCommand::Bridge { ref action } if action.as_deref() == Some("reconnect")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "chrome", "start"])
                .unwrap()
                .command,
            CliCommand::Chrome { ref action } if action.as_deref() == Some("start")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "remote-setup", "check"])
                .unwrap()
                .command,
            CliCommand::RemoteSetup { ref action } if action.as_deref() == Some("check")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "web-setup", "check"])
                .unwrap()
                .command,
            CliCommand::RemoteSetup { ref action } if action.as_deref() == Some("check")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "remote-env", "env-1"])
                .unwrap()
                .command,
            CliCommand::RemoteEnv { ref selected_id } if selected_id.as_deref() == Some("env-1")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "release-notes"])
                .unwrap()
                .command,
            CliCommand::ReleaseNotes
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "extra-usage"])
                .unwrap()
                .command,
            CliCommand::ExtraUsage
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "reload-plugins"])
                .unwrap()
                .command,
            CliCommand::ReloadPlugins
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "init", "demo"])
                .unwrap()
                .command,
            CliCommand::Init { ref name } if name.as_deref() == Some("demo")
        ));
    }

    /// 校验旧 TypeScript `commands.ts` 中的正式 name/alias 继续进入真实 Rust 命令。
    #[test]
    fn legacy_ts_command_names_and_aliases_are_real_commands() {
        assert!(matches!(
            super::parse_cli_args(["poem", "auth", "login", "--api-key", "sk-1234567890"])
                .unwrap()
                .command,
            CliCommand::Login { ref api_key, .. } if api_key == "sk-1234567890"
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "auth", "logout"])
                .unwrap()
                .command,
            CliCommand::Logout
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "fork", "feature-a"])
                .unwrap()
                .command,
            CliCommand::Branch { ref name } if name.as_deref() == Some("feature-a")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "brief"]).unwrap().command,
            CliCommand::Brief
        ));
        assert!(super::parse_cli_args(["poem", "think-back", "status"]).is_err());
        assert!(super::parse_cli_args(["poem", "update"]).is_err());
    }

    /// 校验旧版 TypeScript `aliases` 字段声明的正式别名不会落入未知命令。
    #[test]
    fn legacy_ts_declared_command_aliases_are_real_commands() {
        assert!(matches!(
            super::parse_cli_args(["poem", "settings", "list"])
                .unwrap()
                .command,
            CliCommand::ConfigList
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "settings", "reset", "theme"])
                .unwrap()
                .command,
            CliCommand::ConfigReset { ref key, .. } if key == "theme"
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "quit"]).unwrap().command,
            CliCommand::Exit
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "reset"]).unwrap().command,
            CliCommand::Clear
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "new"]).unwrap().command,
            CliCommand::Clear
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "rc", "status"])
                .unwrap()
                .command,
            CliCommand::Bridge { ref action } if action.as_deref() == Some("status")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "bridge-kick", "poll", "404"])
                .unwrap()
                .command,
            CliCommand::BridgeKick { ref args } if args == &vec!["poll".to_string(), "404".to_string()]
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "remote-control", "status"])
                .unwrap()
                .command,
            CliCommand::Bridge { ref action } if action.as_deref() == Some("status")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "allowed-tools"])
                .unwrap()
                .command,
            CliCommand::Permissions
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "plugins"]).unwrap().command,
            CliCommand::PluginList
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "marketplace"])
                .unwrap()
                .command,
            CliCommand::PluginList
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "remote", "list"])
                .unwrap()
                .command,
            CliCommand::SessionList
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "bashes"]).unwrap().command,
            CliCommand::TasksList
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "checkpoint", "2"])
                .unwrap()
                .command,
            CliCommand::Rewind { steps: Some(2) }
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "bug", "report"])
                .unwrap()
                .command,
            CliCommand::Feedback { ref action } if action.as_deref() == Some("report")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "bug", "report", "crash", "on", "enter"])
                .unwrap()
                .command,
            CliCommand::Feedback { ref action } if action.as_deref() == Some("report crash on enter")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "ios", "pair"])
                .unwrap()
                .command,
            CliCommand::Mobile { ref action } if action.as_deref() == Some("pair")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "android", "pair"])
                .unwrap()
                .command,
            CliCommand::Mobile { ref action } if action.as_deref() == Some("pair")
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "sandbox", "exclude", "npm", "run", "test:*"])
                .unwrap()
                .command,
            CliCommand::SandboxToggle { ref toggle } if toggle.as_deref() == Some("exclude npm run test:*")
        ));
    }

    /// 校验旧版命令清单不再把已兼容命令算作 pending。
    #[test]
    fn legacy_command_catalog_has_no_current_pending_gaps() {
        assert!(super::parse_cli_args(["poem", "assistant"]).is_err());
        assert!(matches!(
            super::parse_cli_args(["poem", "install-github-app"])
                .unwrap()
                .command,
            CliCommand::InstallGithubApp { .. }
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "install", "--force", "stable"])
                .unwrap()
                .command,
            CliCommand::Install { ref args } if args == &vec!["--force".to_string(), "stable".to_string()]
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "btw", "what", "changed"])
                .unwrap()
                .command,
            CliCommand::Btw { ref question } if question == "what changed"
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "install-slack-app"])
                .unwrap()
                .command,
            CliCommand::InstallSlackApp
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "passes"]).unwrap().command,
            CliCommand::Passes
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "rate-limit-options"])
                .unwrap()
                .command,
            CliCommand::RateLimitOptions
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "terminalSetup"])
                .unwrap()
                .command,
            CliCommand::TerminalSetup { .. }
        ));
    }

    /// 校验旧版禁用隐藏 stub 不再阻塞真实迁移缺口。
    #[test]
    fn disabled_legacy_stubs_are_not_pending_commands() {
        for command in [
            "agents-platform",
            "ant-trace",
            "autofix-pr",
            "backfill-sessions",
            "break-cache",
            "bughunter",
            "ctx_viz",
            "debug-tool-call",
            "env",
            "good-poem",
            "mock-limits",
            "oauth-refresh",
            "perf-issue",
            "reset-limits",
        ] {
            assert!(
                is_disabled_legacy_stub_command(command),
                "disabled legacy stub should be explicitly cataloged: {command}"
            );
            let error = super::parse_cli_args(["poem", command]).unwrap_err();
            assert!(
                error.error_code() == "0xP0003001"
                    && matches!(&error, CliError::InvalidArgs { reason } if reason.contains(command)),
                "disabled legacy stub should fail with explicit evidence text: {command}; {error}"
            );
        }
    }

    /// 校验 TS slash tree 中明确隐藏禁用的 stub 不会被顶层解析暴露为可执行命令。
    #[test]
    fn ts_hidden_disabled_slash_stubs_are_rejected_at_parser_boundary() {
        for command in ["issue", "onboarding", "share", "summary"] {
            assert!(
                !is_disabled_legacy_stub_command(command),
                "hidden slash stub should stay out of legacy non-slash stub catalog: {command}"
            );
            assert!(
                is_ts_hidden_disabled_slash_stub_command(command),
                "hidden slash stub should be explicitly cataloged: {command}"
            );
            let error = super::parse_cli_args(["poem", command]).unwrap_err();
            assert!(
                error.error_code() == "0xP0003001"
                    && matches!(&error, CliError::InvalidArgs { reason } if reason.contains(command)),
                "hidden slash stub should fail at parser boundary: {command}; {error}"
            );
        }
        assert!(!is_ts_hidden_disabled_slash_stub_command("teleport"));
        assert!(matches!(
            super::parse_cli_args(["poem", "teleport"]).unwrap().command,
            CliCommand::Teleport { .. }
        ));
    }

    /// 校验 advisor 已从旧版 pending catalog 迁移为 Rust 本地命令。
    #[test]
    fn advisor_command_is_migrated_not_pending() {
        assert!(!is_disabled_legacy_stub_command("advisor"));
        assert!(matches!(
            super::parse_cli_args(["poem", "advisor", "opus"])
                .unwrap()
                .command,
            CliCommand::Advisor { ref arg } if arg.as_deref() == Some("opus")
        ));
    }

    /// 校验 TypeScript feature-gated `/brief` 已从 pending catalog 迁移为 Rust 本地命令。
    #[test]
    fn brief_command_is_migrated_not_pending() {
        assert!(!is_disabled_legacy_stub_command("brief"));
        assert!(matches!(
            super::parse_cli_args(["poem", "brief"]).unwrap().command,
            CliCommand::Brief
        ));
    }

    /// 校验 `/brief` 复刻旧版 local-jsx 可观察状态切换语义。
    #[test]
    fn run_cli_brief_toggles_state_and_meta_messages_like_ts() {
        let mut context = CliContext::snapshot();
        let enabled = run_cli(CliCommand::Brief, &mut context).unwrap();
        assert!(enabled.stdout.contains("Brief-only mode enabled"));
        assert!(enabled.stdout.contains("is_brief_only=true"));
        assert!(enabled.stdout.contains("user_msg_opt_in=true"));
        assert!(
            enabled
                .stdout
                .contains("Native brief preference is \"true\"")
        );
        assert!(
            enabled
                .stdout
                .contains("does not hide assistant/tool output")
        );
        assert!(!enabled.stdout.contains("is hidden from the user's view"));
        assert!(!enabled.stdout.contains("{{host."));
        assert!(context.is_brief_only);
        assert!(context.user_msg_opt_in);
        assert_eq!(context.brief_meta_messages.len(), 1);

        let disabled = run_cli(CliCommand::Brief, &mut context).unwrap();
        assert!(disabled.stdout.contains("Brief-only mode disabled"));
        assert!(disabled.stdout.contains("is_brief_only=false"));
        assert!(disabled.stdout.contains("user_msg_opt_in=false"));
        assert!(disabled.stdout.contains("reply with plain text"));
        assert!(
            disabled
                .stdout
                .contains("Native brief preference is \"false\"")
        );
        assert!(!disabled.stdout.contains("no longer available"));
        assert!(!context.is_brief_only);
        assert!(!context.user_msg_opt_in);
    }

    /// 校验旧版 `/brief` 授权门只阻止开启，不阻止关闭。
    #[test]
    fn run_cli_brief_entitlement_only_blocks_enable_like_ts() {
        let mut denied = CliContext::snapshot().with_brief_entitled(false);
        let blocked = run_cli(CliCommand::Brief, &mut denied).unwrap_err();
        assert!(
            blocked
                .to_string()
                .contains("Brief mode is not enabled by this host configuration")
        );
        assert!(!denied.is_brief_only);
        assert!(!denied.user_msg_opt_in);

        denied.is_brief_only = true;
        denied.user_msg_opt_in = true;
        let disabled = run_cli(CliCommand::Brief, &mut denied).unwrap();
        assert!(disabled.stdout.contains("Brief-only mode disabled"));
        assert!(!denied.is_brief_only);
        assert!(!denied.user_msg_opt_in);
    }

    /// 校验 Kairos active 时 `/brief` 不额外注入 system reminder。
    #[test]
    fn run_cli_brief_skips_meta_message_when_kairos_active_like_ts() {
        let mut context = CliContext::snapshot().with_kairos_active(true);
        let output = run_cli(CliCommand::Brief, &mut context).unwrap();
        assert!(output.stdout.contains("Brief-only mode enabled"));
        assert!(!output.stdout.contains("meta_message="));
        assert!(context.brief_meta_messages.is_empty());
    }

    /// 校验 insights 已从旧版 pending catalog 迁移为真实 Rust 命令。
    #[test]
    fn insights_command_is_migrated_not_pending() {
        assert!(matches!(
            super::parse_cli_args(["poem", "insights"]).unwrap().command,
            CliCommand::Insights { args: None }
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "insights", "--homespaces"])
                .unwrap()
                .command,
            CliCommand::Insights { ref args } if args.as_deref() == Some("--homespaces")
        ));
    }

    /// 校验 security-review 已从旧版 pending catalog 迁移为真实 Rust 命令。
    #[test]
    fn security_review_command_is_migrated_not_pending() {
        assert!(matches!(
            super::parse_cli_args(["poem", "security-review"])
                .unwrap()
                .command,
            CliCommand::SecurityReview { base_ref: None }
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "security-review", "main"])
                .unwrap()
                .command,
            CliCommand::SecurityReview { ref base_ref } if base_ref.as_deref() == Some("main")
        ));
    }

    /// 校验 ultrareview 已从旧版 pending catalog 迁移为真实 Rust 命令。
    #[test]
    fn ultrareview_command_is_migrated_not_pending() {
        assert!(matches!(
            super::parse_cli_args(["poem", "ultrareview"])
                .unwrap()
                .command,
            CliCommand::Ultrareview { args: None }
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "ultrareview", "123"])
                .unwrap()
                .command,
            CliCommand::Ultrareview { ref args } if args.as_deref() == Some("123")
        ));
    }

    #[derive(Debug)]
    struct CommandUltrareviewRuntime {
        session: Option<UltrareviewRemoteSessionLikeTs>,
        requests: Mutex<Vec<UltrareviewTeleportRequestPlanLikeTs>>,
    }

    impl CommandUltrareviewRuntime {
        fn new(session: Option<UltrareviewRemoteSessionLikeTs>) -> Self {
            Self {
                session,
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    impl UltrareviewTeleportRuntimeLikeTs for CommandUltrareviewRuntime {
        fn teleport(
            &self,
            request: &UltrareviewTeleportRequestPlanLikeTs,
        ) -> Result<Option<UltrareviewRemoteSessionLikeTs>, CliError> {
            self.requests.lock().unwrap().push(request.clone());
            Ok(self.session.clone())
        }
    }

    #[derive(Debug, Default)]
    struct CommandTeleportSessionRuntime {
        connected: bool,
        connect_calls: usize,
        disconnect_calls: usize,
        events: Vec<poem_remote::SessionEvent>,
    }

    impl teleport::TeleportSessionRuntime for CommandTeleportSessionRuntime {
        fn connect(&mut self) -> Result<(), poem_remote::RemoteError> {
            self.connected = true;
            self.connect_calls += 1;
            self.events.push(poem_remote::SessionEvent::Connected);
            Ok(())
        }

        fn step_once(
            &mut self,
        ) -> Result<(Vec<poem_remote::SessionEvent>, usize), poem_remote::RemoteError> {
            Ok((
                vec![poem_remote::SessionEvent::UserMessage(
                    poem_remote::SDKMessage::new(poem_remote::SDKMessageType::User, "hello"),
                )],
                0,
            ))
        }

        fn run_until_idle(
            &mut self,
            _config: poem_remote::RemoteSessionRuntimeRunConfig,
        ) -> Result<teleport::TeleportRuntimeRunSummary, poem_remote::RemoteError> {
            Ok(teleport::TeleportRuntimeRunSummary {
                events: vec![poem_remote::SessionEvent::UserMessage(
                    poem_remote::SDKMessage::new(poem_remote::SDKMessageType::User, "hello"),
                )],
                flushed_responses: 0,
                steps: 1,
                reconnects: 0,
                stop_reason: poem_remote::RemoteSessionRuntimeStopReason::Idle,
            })
        }

        fn flush_pending_responses(&mut self) -> Result<usize, poem_remote::RemoteError> {
            Ok(0)
        }

        fn disconnect(&mut self) {
            self.connected = false;
            self.disconnect_calls += 1;
            self.events.push(poem_remote::SessionEvent::Disconnected);
        }

        fn state(&self) -> poem_remote::SessionState {
            if self.connected {
                poem_remote::SessionState::Connected
            } else {
                poem_remote::SessionState::Disconnected
            }
        }

        fn is_connected(&self) -> bool {
            self.connected
        }

        fn last_sequence_num(&self) -> u64 {
            9
        }

        fn take_events(&mut self) -> Vec<poem_remote::SessionEvent> {
            std::mem::take(&mut self.events)
        }
    }

    #[derive(Debug, Default)]
    struct CommandUltrareviewSessionRuntime {
        summary: Option<teleport::TeleportRuntimeRunSummary>,
        run_calls: usize,
    }

    impl CommandUltrareviewSessionRuntime {
        fn new(summary: teleport::TeleportRuntimeRunSummary) -> Self {
            Self {
                summary: Some(summary),
                run_calls: 0,
            }
        }
    }

    impl teleport::TeleportSessionRuntime for CommandUltrareviewSessionRuntime {
        fn connect(&mut self) -> Result<(), poem_remote::RemoteError> {
            Ok(())
        }

        fn step_once(
            &mut self,
        ) -> Result<(Vec<poem_remote::SessionEvent>, usize), poem_remote::RemoteError> {
            Ok((Vec::new(), 0))
        }

        fn run_until_idle(
            &mut self,
            _config: poem_remote::RemoteSessionRuntimeRunConfig,
        ) -> Result<teleport::TeleportRuntimeRunSummary, poem_remote::RemoteError> {
            self.run_calls += 1;
            Ok(self
                .summary
                .take()
                .unwrap_or(teleport::TeleportRuntimeRunSummary {
                    events: Vec::new(),
                    flushed_responses: 0,
                    steps: 0,
                    reconnects: 0,
                    stop_reason: poem_remote::RemoteSessionRuntimeStopReason::Idle,
                }))
        }

        fn flush_pending_responses(&mut self) -> Result<usize, poem_remote::RemoteError> {
            Ok(0)
        }

        fn disconnect(&mut self) {}

        fn state(&self) -> poem_remote::SessionState {
            poem_remote::SessionState::Connected
        }

        fn is_connected(&self) -> bool {
            true
        }

        fn last_sequence_num(&self) -> u64 {
            0
        }

        fn take_events(&mut self) -> Vec<poem_remote::SessionEvent> {
            Vec::new()
        }
    }

    fn ultrareview_command_context_ready() -> CliContext {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "false".to_string());
        context
            .config
            .insert("ultrareview.baseBranch".to_string(), "main".to_string());
        context.config.insert(
            "ultrareview.mergeBaseSha".to_string(),
            "abcdef1234567890".to_string(),
        );
        context
    }

    /// 校验默认 run_cli 未注入 product runtime 时保持 fail-closed 规划输出。
    #[test]
    fn run_cli_ultrareview_without_runtime_stays_fail_closed_plan_like_ts() {
        let mut help_context = CliContext::snapshot();
        for flag in ["--help", "-h", "help"] {
            let help = run_cli(
                CliCommand::Ultrareview {
                    args: Some(flag.into()),
                },
                &mut help_context,
            )
            .unwrap();
            assert!(help.stdout.contains("Usage: poem ultrareview [PR-number]"));
            assert!(
                help.stdout
                    .contains("Displaying this help does not start a review")
            );
            assert!(
                !help
                    .stdout
                    .contains("system-prompt-explain-code-review-ultra")
            );
        }
        let mut context = ultrareview_command_context_ready();

        let output = run_cli(CliCommand::Ultrareview { args: None }, &mut context).unwrap_err();
        let output = output.to_string();

        assert!(output.contains("ultrareview: remote launch plan"));
        assert!(output.contains("command=/ultrareview"));
        assert!(output.contains("mode=branch"));
        assert!(output.contains("runtime.teleport.use_bundle=true"));
        assert!(
            output.contains("blocked=remote ultrareview launch requires product teleport runtime")
        );
    }

    #[test]
    fn run_cli_teleport_with_runtime_uses_real_session_runtime_boundary() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("permissionMode".to_string(), "allow".to_string());
        let mut runtime = CommandTeleportSessionRuntime::default();

        let output = run_cli_with_runtime_options(
            CliCommand::Teleport {
                action: Some("start".to_string()),
            },
            &mut context,
            CliRuntimeOptions {
                ultrareview_teleport_runtime: None,
                ultrareview_task_manager: None,
                ultrareview_output_store: None,
                ultrareview_metadata_store: None,
                spawned_at_ms: None,
                session_ingress_url: None,
                ultrareview_session_runtime: None,
                teleport_session_runtime: Some(&mut runtime),
                slack_app_url_opener: None,
            },
        )
        .unwrap();

        assert_eq!(runtime.connect_calls, 1);
        assert_eq!(runtime.disconnect_calls, 0);
        assert!(output.stdout.contains("action=start"));
        assert!(output.stdout.contains("final_state=connected"));
        assert!(output.stdout.contains("connected=true"));
        assert!(output.stdout.contains("last_sequence_num=9"));
        assert!(output.stdout.contains("executes_network=true"));
        assert!(output.stdout.contains("executes_remote_launch=true"));
        assert!(!output.stdout.contains("blocked=teleport"));
        assert!(output.stdout.contains("event[0]=connected"));
    }

    #[test]
    fn run_cli_teleport_execute_network_requires_explicit_credentials() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("permissionMode".to_string(), "allow".to_string());
        context
            .config
            .insert("teleport.executeNetwork".to_string(), "true".to_string());

        let error = run_cli(
            CliCommand::Teleport {
                action: Some("start".to_string()),
            },
            &mut context,
        )
        .unwrap_err();

        assert!(matches!(error, CliError::Config { .. }));
        assert!(error.to_string().contains("teleport.apiBaseUrl"));
    }

    #[tokio::test]
    async fn run_cli_teleport_execute_network_builds_remote_session_runtime() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/code/sessions/cse_runtime/bridge"))
            .and(header("authorization", "Bearer access-token"))
            .and(header("x-trusted-device-token", "device-token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "worker_jwt": "worker-token",
                "api_base_url": server.uri(),
                "expires_in": 3600,
                "worker_epoch": 1
            })))
            .expect(1)
            .mount(&server)
            .await;
        let payload = serde_json::json!({
            "type": "control_request",
            "request_id": "req-init",
            "request": {"subtype": "initialize"}
        });
        let event = serde_json::json!({
            "event_id": "evt-12",
            "sequence_num": 12,
            "payload": payload
        });
        let body = format!("event: client_event\nid: 12\ndata: {event}\n\n");
        Mock::given(method("GET"))
            .and(path(
                "/v2/session_ingress/session/cse_runtime/events/stream",
            ))
            .and(header("authorization", "Bearer worker-token"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v2/session_ingress/session/cse_runtime/events"))
            .and(header("authorization", "Bearer worker-token"))
            .and(wiremock::matchers::body_string_contains(
                r#""type":"control_response""#,
            ))
            .and(wiremock::matchers::body_string_contains(
                r#""request_id":"req-init""#,
            ))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let base_url = server.uri();
        let output = tokio::task::spawn_blocking(move || {
            let mut context = CliContext::snapshot();
            context
                .config
                .insert("permissionMode".to_string(), "allow".to_string());
            context
                .config
                .insert("teleport.executeNetwork".to_string(), "true".to_string());
            context
                .config
                .insert("teleport.apiBaseUrl".to_string(), base_url);
            context.config.insert(
                "teleport.accessToken".to_string(),
                "access-token".to_string(),
            );
            context
                .config
                .insert("teleport.orgUuid".to_string(), "org-runtime".to_string());
            context.config.insert(
                "teleport.trustedDeviceToken".to_string(),
                "device-token".to_string(),
            );
            context
                .config
                .insert("teleport.title".to_string(), "Runtime teleport".to_string());
            context
                .config
                .insert("teleport.tags".to_string(), "teleport,rust".to_string());
            context
                .config
                .insert("teleport.sessionId".to_string(), "cse_runtime".to_string());
            context
                .config
                .insert("teleport.runtimeMaxSteps".to_string(), "1".to_string());
            run_cli(
                CliCommand::Teleport {
                    action: Some("reconnect".to_string()),
                },
                &mut context,
            )
        })
        .await
        .unwrap();
        let output = match output {
            Ok(output) => output,
            Err(error) => {
                let requests = server.received_requests().await.unwrap_or_default();
                let observed = requests
                    .iter()
                    .map(|request| {
                        format!(
                            "{} {} {}",
                            request.method,
                            request.url.path(),
                            String::from_utf8_lossy(&request.body)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                panic!("teleport network runtime failed: {error}; observed requests:\n{observed}");
            }
        };

        assert!(output.stdout.contains("action=reconnect"));
        assert!(output.stdout.contains("executes_network=true"));
        assert!(output.stdout.contains("executes_remote_launch=true"));
        assert!(output.stdout.contains("final_state=connected"));
        assert!(output.stdout.contains("last_sequence_num=12"));
        assert!(output.stdout.contains("session_id=cse_runtime"));
        assert!(output.stdout.contains("handoff_session_id=cse_runtime"));
        assert!(output.stdout.contains("handoff_can_take_over=true"));
        assert!(
            output
                .stdout
                .contains("event[0]=control_responses_flushed:1")
        );
        assert!(output.stdout.contains("runtime_steps:"));
        assert!(output.stdout.contains("runtime_reconnects:"));
        assert!(output.stdout.contains("runtime_stop_reason:"));
        assert!(output.stdout.contains("connected"));
        assert!(!output.stdout.contains("blocked=teleport"));
    }

    #[tokio::test]
    async fn run_cli_teleport_stop_archives_existing_session_without_fetching_worker_credentials() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/sessions/session_runtime/archive"))
            .and(header("authorization", "Bearer access-token"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let base_url = server.uri();
        let output = tokio::task::spawn_blocking(move || {
            let mut context = CliContext::snapshot();
            context
                .config
                .insert("permissionMode".to_string(), "allow".to_string());
            context
                .config
                .insert("teleport.executeNetwork".to_string(), "true".to_string());
            context
                .config
                .insert("teleport.apiBaseUrl".to_string(), base_url);
            context.config.insert(
                "teleport.accessToken".to_string(),
                "access-token".to_string(),
            );
            context
                .config
                .insert("teleport.sessionId".to_string(), "cse_runtime".to_string());
            run_cli(
                CliCommand::Teleport {
                    action: Some("stop".to_string()),
                },
                &mut context,
            )
        })
        .await
        .unwrap()
        .unwrap();

        assert!(output.stdout.contains("action=stop"));
        assert!(output.stdout.contains("session_id=cse_runtime"));
        assert!(output.stdout.contains("final_state=disconnected"));
        assert!(output.stdout.contains("executes_network=true"));
        assert!(output.stdout.contains("executes_remote_launch=false"));
        assert!(!output.stdout.contains("blocked=teleport"));
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(
            requests[0].url.path(),
            "/v1/sessions/session_runtime/archive"
        );
    }

    /// 校验命令层注入 runtime 后会执行 TS teleport/register/success 边界。
    #[test]
    fn run_cli_ultrareview_with_runtime_executes_teleport_and_registration_like_ts() {
        let mut context = ultrareview_command_context_ready();
        context.config.insert(
            "ultrareview.repository".to_string(),
            "poem/poem".to_string(),
        );
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "true".to_string());
        context
            .config
            .insert("ultrareview.reviewsRemaining".to_string(), "0".to_string());
        context.config.insert(
            "ultrareview.extraUsageEnabled".to_string(),
            "true".to_string(),
        );
        context
            .config
            .insert("ultrareview.availableBalance".to_string(), "12".to_string());
        context.config.insert(
            "ultrareview.overageConfirmed".to_string(),
            "true".to_string(),
        );
        let runtime = CommandUltrareviewRuntime::new(Some(UltrareviewRemoteSessionLikeTs {
            id: "cse_cmd".to_string(),
            title: "Remote review".to_string(),
        }));
        let mut task_manager = TaskManager::default();
        let sidecar_root = std::env::temp_dir().join(format!(
            "poem-cli-ultrareview-sidecar-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let output_store = TaskOutputDiskStore::new(sidecar_root.join("temp").join("tasks"));
        let metadata_store = RemoteAgentMetadataStore::new(&sidecar_root, "session-cmd");

        let output = run_cli_with_runtime_options(
            CliCommand::Ultrareview {
                args: Some("42".to_string()),
            },
            &mut context,
            CliRuntimeOptions {
                ultrareview_teleport_runtime: Some(&runtime),
                ultrareview_task_manager: Some(&mut task_manager),
                ultrareview_output_store: Some(&output_store),
                ultrareview_metadata_store: Some(&metadata_store),
                spawned_at_ms: Some(424242),
                session_ingress_url: None,
                ultrareview_session_runtime: None,
                teleport_session_runtime: None,
                slack_app_url_opener: None,
            },
        )
        .unwrap();

        assert_eq!(runtime.requests.lock().unwrap().len(), 1);
        let tasks = task_manager.list();
        assert_eq!(tasks.len(), 1);
        let task = tasks.first().unwrap();
        assert_eq!(task.kind, TaskKind::RemoteAgent);
        assert_eq!(task.status, TaskStatus::Running);
        assert!(task.is_background);
        assert_eq!(task.title, "Remote review");
        assert_eq!(task.description, "Remote review");
        assert_eq!(task.metadata.get("remoteTaskType").unwrap(), "ultrareview");
        assert_eq!(task.metadata.get("sessionId").unwrap(), "cse_cmd");
        assert_eq!(task.metadata.get("command").unwrap(), "/ultrareview 42");
        assert_eq!(task.metadata.get("title").unwrap(), "Remote review");
        assert_eq!(task.metadata.get("isRemoteReview").unwrap(), true);
        assert_eq!(task.metadata.get("notified").unwrap(), false);
        assert_eq!(task.metadata.get("startTime").unwrap(), 424242);
        assert_eq!(task.metadata.get("outputOffset").unwrap(), 0);
        assert_eq!(task.metadata.get("pollStartedAt").unwrap(), 424242);
        assert!(task.id.as_str().starts_with('r'));
        assert_eq!(task.id.as_str().len(), 9);
        let output_file = output_store.output_path(&task.id);
        assert_eq!(
            task.metadata.get("outputFile").unwrap(),
            &serde_json::Value::from(output_file.display().to_string())
        );
        assert!(output_file.is_file());
        assert_eq!(std::fs::read_to_string(&output_file).unwrap(), "");
        let persisted = metadata_store.read(&task.id).unwrap().unwrap();
        assert_eq!(persisted.task_id, task.id);
        assert_eq!(persisted.remote_task_type, "ultrareview");
        assert_eq!(persisted.session_id, "cse_cmd");
        assert_eq!(persisted.title, "Remote review");
        assert_eq!(persisted.command, "/ultrareview 42");
        assert_eq!(persisted.spawned_at_ms, 424242);
        assert_eq!(persisted.is_remote_review, Some(true));
        let raw_sidecar: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(metadata_store.metadata_path(&task.id)).unwrap(),
        )
        .unwrap();
        assert!(raw_sidecar.get("startTime").is_none());
        assert!(raw_sidecar.get("outputFile").is_none());
        assert!(raw_sidecar.get("outputOffset").is_none());
        assert!(raw_sidecar.get("pollStartedAt").is_none());
        assert_eq!(metadata_store.list().unwrap(), vec![persisted]);
        assert!(output.stdout.contains("ultrareview: remote launch runtime"));
        assert!(
            output
                .stdout
                .contains("teleport.description=ultrareview: poem/poem#42")
        );
        assert!(
            output
                .stdout
                .contains("teleport.branch_name=refs/pull/42/head")
        );
        assert!(output.stdout.contains("teleport.use_bundle=false"));
        assert!(
            output
                .stdout
                .contains("teleport.env.BUGHUNTER_PR_NUMBER=42")
        );
        assert!(
            output
                .stdout
                .contains("teleport.env.BUGHUNTER_REPOSITORY=poem/poem")
        );
        assert!(
            output
                .stdout
                .contains("registration.remote_task_type=ultrareview")
        );
        assert!(output.stdout.contains("registration.session_id=cse_cmd"));
        assert!(
            output
                .stdout
                .contains("registration.command=/ultrareview 42")
        );
        assert!(output.stdout.contains("registration.is_remote_review=true"));
        assert!(output.stdout.contains("task_manager.session_id=cse_cmd"));
        assert!(output.stdout.contains("task_manager.output_file="));
        assert!(output.stdout.contains("task_manager.metadata_file="));
        assert!(output.stdout.contains("outcome=content_blocks"));
        assert!(output.stdout.contains("outcome.should_query=true"));
        assert!(output.stdout.contains("outcome.text=Ultrareview launched for poem/poem#42. Open the remote session: https://poem.ai/code/session_cmd This review bills as Extra Usage."));
        let _ = std::fs::remove_dir_all(sidecar_root);
    }

    #[test]
    fn run_cli_ultrareview_with_session_runtime_syncs_remote_task_output_like_ts() {
        let mut context = ultrareview_command_context_ready();
        context.config.insert(
            "ultrareview.repository".to_string(),
            "poem/poem".to_string(),
        );
        context
            .config
            .insert("ultrareview.quotaKnown".to_string(), "true".to_string());
        context
            .config
            .insert("ultrareview.reviewsRemaining".to_string(), "1".to_string());
        let runtime = CommandUltrareviewRuntime::new(Some(UltrareviewRemoteSessionLikeTs {
            id: "cse_sync".to_string(),
            title: "Remote review sync".to_string(),
        }));
        let mut session_runtime =
            CommandUltrareviewSessionRuntime::new(teleport::TeleportRuntimeRunSummary {
                events: vec![
                    poem_remote::SessionEvent::AssistantMessage(poem_remote::SDKMessage::new(
                        poem_remote::SDKMessageType::Assistant,
                        "review output",
                    )),
                    poem_remote::SessionEvent::SystemMessage(poem_remote::SDKMessage::new(
                        poem_remote::SDKMessageType::Status,
                        "status line",
                    )),
                    poem_remote::SessionEvent::Failed("remote failed".to_string()),
                ],
                flushed_responses: 2,
                steps: 3,
                reconnects: 1,
                stop_reason: poem_remote::RemoteSessionRuntimeStopReason::MaxSteps,
            });
        let mut task_manager = TaskManager::default();
        let sidecar_root = std::env::temp_dir().join(format!(
            "poem-cli-ultrareview-sync-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let output_store = TaskOutputDiskStore::new(sidecar_root.join("temp").join("tasks"));
        let metadata_store = RemoteAgentMetadataStore::new(&sidecar_root, "session-sync");

        let output = run_cli_with_runtime_options(
            CliCommand::Ultrareview {
                args: Some("42".to_string()),
            },
            &mut context,
            CliRuntimeOptions {
                ultrareview_teleport_runtime: Some(&runtime),
                ultrareview_task_manager: Some(&mut task_manager),
                ultrareview_output_store: Some(&output_store),
                ultrareview_metadata_store: Some(&metadata_store),
                spawned_at_ms: Some(525252),
                session_ingress_url: None,
                ultrareview_session_runtime: Some(&mut session_runtime),
                teleport_session_runtime: None,
                slack_app_url_opener: None,
            },
        )
        .unwrap();

        assert_eq!(session_runtime.run_calls, 1);
        assert!(output.stdout.contains("session_runtime.steps=3"));
        assert!(output.stdout.contains("session_runtime.reconnects=1"));
        assert!(
            output
                .stdout
                .contains("session_runtime.stop_reason=max_steps")
        );
        assert!(output.stdout.contains("session_runtime.marked_failed=true"));
        assert!(
            output
                .stdout
                .contains("session_runtime.marked_completed=false")
        );
        assert!(
            output
                .stdout
                .contains("session_runtime.removed_remote_metadata=true")
        );
        let tasks = task_manager.list();
        assert_eq!(tasks.len(), 1);
        let task = tasks.first().unwrap();
        assert_eq!(task.status, TaskStatus::Failed);
        assert_eq!(task.output.stdout, "review output\nstatus line\n");
        assert_eq!(task.output.stderr, "remote failed\n");
        assert_eq!(task.metadata.get("notified").unwrap(), true);
        let notification = task
            .metadata
            .get("terminalNotification")
            .and_then(serde_json::Value::as_str)
            .unwrap();
        assert!(notification.contains("<status>failed</status>"));
        assert!(notification.contains("Remote review failed: remote failed"));
        assert_eq!(task.metadata.get("runtimeSteps").unwrap(), 3);
        assert_eq!(task.metadata.get("runtimeReconnects").unwrap(), 1);
        assert_eq!(task.metadata.get("runtimeStopReason").unwrap(), "max_steps");
        assert_eq!(task.metadata.get("flushedControlResponses").unwrap(), 2);
        let output_path = output_store.output_path(&task.id);
        let disk_output = std::fs::read_to_string(output_path).unwrap();
        assert!(disk_output.contains("review output"));
        assert!(disk_output.contains("remote failed"));
        assert!(metadata_store.read(&task.id).unwrap().is_none());
        let _ = std::fs::remove_dir_all(sidecar_root);
    }

    #[test]
    fn run_cli_ultrareview_session_runtime_marks_completed_only_for_terminal_result() {
        let mut context = ultrareview_command_context_ready();
        context.config.insert(
            "ultrareview.repository".to_string(),
            "poem/poem".to_string(),
        );
        let runtime = CommandUltrareviewRuntime::new(Some(UltrareviewRemoteSessionLikeTs {
            id: "cse_done".to_string(),
            title: "Remote review done".to_string(),
        }));
        let mut session_runtime = CommandUltrareviewSessionRuntime::new(
            teleport::TeleportRuntimeRunSummary {
                events: vec![
                    poem_remote::SessionEvent::SystemMessage(poem_remote::SDKMessage::new(
                        poem_remote::SDKMessageType::Status,
                        r#"{"type":"status","status":"completed","message":"not terminal by itself"}"#,
                    )),
                    poem_remote::SessionEvent::SystemMessage(poem_remote::SDKMessage::new(
                        poem_remote::SDKMessageType::Result,
                        r#"{"type":"result","subtype":"success","result":"final review text"}"#,
                    )),
                ],
                flushed_responses: 0,
                steps: 1,
                reconnects: 0,
                stop_reason: poem_remote::RemoteSessionRuntimeStopReason::Idle,
            },
        );
        let mut task_manager = TaskManager::default();
        let sidecar_root = std::env::temp_dir().join(format!(
            "poem-cli-ultrareview-complete-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let output_store = TaskOutputDiskStore::new(sidecar_root.join("temp").join("tasks"));
        let metadata_store = RemoteAgentMetadataStore::new(&sidecar_root, "session-done");

        let output = run_cli_with_runtime_options(
            CliCommand::Ultrareview {
                args: Some("42".to_string()),
            },
            &mut context,
            CliRuntimeOptions {
                ultrareview_teleport_runtime: Some(&runtime),
                ultrareview_task_manager: Some(&mut task_manager),
                ultrareview_output_store: Some(&output_store),
                ultrareview_metadata_store: Some(&metadata_store),
                spawned_at_ms: Some(626262),
                session_ingress_url: None,
                ultrareview_session_runtime: Some(&mut session_runtime),
                teleport_session_runtime: None,
                slack_app_url_opener: None,
            },
        )
        .unwrap();

        assert!(
            output
                .stdout
                .contains("session_runtime.marked_failed=false")
        );
        assert!(
            output
                .stdout
                .contains("session_runtime.marked_completed=true")
        );
        assert!(
            output
                .stdout
                .contains("session_runtime.removed_remote_metadata=true")
        );
        let task = task_manager.list().into_iter().next().unwrap();
        assert_eq!(task.status, TaskStatus::Finished);
        assert_eq!(task.metadata.get("result").unwrap(), "final review text");
        assert_eq!(task.metadata.get("notified").unwrap(), true);
        let notification = task
            .metadata
            .get("terminalNotification")
            .and_then(serde_json::Value::as_str)
            .unwrap();
        assert!(notification.contains("<status>completed</status>"));
        assert!(notification.contains("final review text"));
        assert!(task.output.stdout.contains("not terminal by itself"));
        assert!(metadata_store.read(&task.id).unwrap().is_none());
        let _ = std::fs::remove_dir_all(sidecar_root);
    }

    #[test]
    fn run_cli_ultrareview_session_runtime_terminal_failure_beats_success_like_ts() {
        let mut context = ultrareview_command_context_ready();
        context.config.insert(
            "ultrareview.repository".to_string(),
            "poem/poem".to_string(),
        );
        let runtime = CommandUltrareviewRuntime::new(Some(UltrareviewRemoteSessionLikeTs {
            id: "cse_failed_result".to_string(),
            title: "Remote review failed result".to_string(),
        }));
        let mut session_runtime =
            CommandUltrareviewSessionRuntime::new(teleport::TeleportRuntimeRunSummary {
                events: vec![
                    poem_remote::SessionEvent::SystemMessage(poem_remote::SDKMessage::new(
                        poem_remote::SDKMessageType::Result,
                        r#"{"type":"result","subtype":"success","result":"should not win"}"#,
                    )),
                    poem_remote::SessionEvent::StreamEvent(poem_remote::SDKMessage::new(
                        poem_remote::SDKMessageType::Result,
                        r#"{"type":"result","exitCode":1,"content":"lint failed"}"#,
                    )),
                ],
                flushed_responses: 0,
                steps: 2,
                reconnects: 0,
                stop_reason: poem_remote::RemoteSessionRuntimeStopReason::Idle,
            });
        let mut task_manager = TaskManager::default();
        let sidecar_root = std::env::temp_dir().join(format!(
            "poem-cli-ultrareview-fail-result-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let output_store = TaskOutputDiskStore::new(sidecar_root.join("temp").join("tasks"));
        let metadata_store = RemoteAgentMetadataStore::new(&sidecar_root, "session-failed-result");

        let output = run_cli_with_runtime_options(
            CliCommand::Ultrareview {
                args: Some("42".to_string()),
            },
            &mut context,
            CliRuntimeOptions {
                ultrareview_teleport_runtime: Some(&runtime),
                ultrareview_task_manager: Some(&mut task_manager),
                ultrareview_output_store: Some(&output_store),
                ultrareview_metadata_store: Some(&metadata_store),
                spawned_at_ms: Some(727272),
                session_ingress_url: None,
                ultrareview_session_runtime: Some(&mut session_runtime),
                teleport_session_runtime: None,
                slack_app_url_opener: None,
            },
        )
        .unwrap();

        assert!(output.stdout.contains("session_runtime.marked_failed=true"));
        assert!(
            output
                .stdout
                .contains("session_runtime.marked_completed=false")
        );
        assert!(
            output
                .stdout
                .contains("session_runtime.terminal_notification_bytes=")
        );
        let task = task_manager.list().into_iter().next().unwrap();
        assert_eq!(task.status, TaskStatus::Failed);
        assert_eq!(task.metadata.get("error").unwrap(), "lint failed");
        assert!(!task.metadata.contains_key("result"));
        let notification = task
            .metadata
            .get("terminalNotification")
            .and_then(serde_json::Value::as_str)
            .unwrap();
        assert!(notification.contains("<status>failed</status>"));
        assert!(notification.contains("lint failed"));
        assert!(metadata_store.read(&task.id).unwrap().is_none());
        let _ = std::fs::remove_dir_all(sidecar_root);
    }

    /// 校验 branch bundle 模式 runtime 返回 null 时，命令层呈现 TS repo-too-large 文案。
    #[test]
    fn run_cli_ultrareview_with_runtime_null_branch_session_renders_repo_too_large_like_ts() {
        let mut context = ultrareview_command_context_ready();
        let runtime = CommandUltrareviewRuntime::new(None);

        let output = run_cli_with_runtime_options(
            CliCommand::Ultrareview { args: None },
            &mut context,
            CliRuntimeOptions {
                ultrareview_teleport_runtime: Some(&runtime),
                ultrareview_task_manager: None,
                ultrareview_output_store: None,
                ultrareview_metadata_store: None,
                spawned_at_ms: None,
                session_ingress_url: None,
                ultrareview_session_runtime: None,
                teleport_session_runtime: None,
                slack_app_url_opener: None,
            },
        )
        .unwrap();

        assert_eq!(runtime.requests.lock().unwrap().len(), 1);
        assert!(output.stdout.contains("ultrareview: remote launch runtime"));
        assert!(output.stdout.contains("teleport.use_bundle=true"));
        assert!(output.stdout.contains("outcome=content_blocks"));
        assert!(output.stdout.contains("outcome.should_query=true"));
        assert!(output.stdout.contains("outcome.text=Repository is too large to bundle for remote review. Try /review for a local review instead."));
        assert!(!output.stdout.contains("registration.remote_task_type="));
    }

    /// 校验版本命令可以通过进程入口模型执行。
    #[test]
    fn version_command_renders_version() {
        let output = super::execute_from_iter(["poem", "--version"]).unwrap();
        assert!(output.stdout.contains("PoemAI"));
        assert_eq!(output.code, 0);
    }

    /// 校验旧 TS 裸 `version` 命令只在 USER_TYPE=ant 内部环境启用。
    #[test]
    fn bare_version_command_is_internal_only_like_ts() {
        assert!(matches!(
            super::parse_cli_args(["poem", "--version"])
                .unwrap()
                .command,
            CliCommand::Version
        ));
        assert!(matches!(
            super::parse_cli_args(["poem", "-V"]).unwrap().command,
            CliCommand::Version
        ));
        let error = super::parse_cli_args(["poem", "version"]).unwrap_err();
        assert!(error.to_string().contains("USER_TYPE=ant"));

        let mut env_values = std::collections::BTreeMap::new();
        env_values.insert("USER_TYPE".to_string(), "ant".to_string());
        let output = super::runtime::execute_with_env(
            vec!["poem".to_string(), "version".to_string()],
            env_values,
            std::path::PathBuf::from("."),
        )
        .unwrap();
        assert!(output.stdout.contains("PoemAI"));
        assert_eq!(output.code, 0);
    }

    /// 校验 help 输出列出已迁移命令与仅内部可见的入口。
    #[test]
    fn help_lists_migrated_and_hidden_internal_commands() {
        let output = super::execute_from_iter(["poem", "--help"]).unwrap();
        assert!(output.stdout.contains("LEGACY COMPAT"));
        assert!(output.stdout.contains("poem session"));
        assert!(output.stdout.contains("poem remote list|resume <id>"));
        assert!(!output.stdout.contains("poem session list|resume <id>"));
        assert!(output.stdout.contains("poem install-github-app"));
        assert!(output.stdout.contains("poem terminal-setup"));
        assert!(output.stdout.contains("poem login"));
        assert!(output.stdout.contains("poem logout"));
        assert!(output.stdout.contains("poem auth"));
        assert!(output.stdout.contains("poem config list|get|set|reset"));
        assert!(output.stdout.contains("poem status"));
        assert!(output.stdout.contains("poem permissions"));
        assert!(output.stdout.contains("poem usage"));
        assert!(output.stdout.contains("poem memory"));
        assert!(output.stdout.contains("poem skills"));
        assert!(output.stdout.contains("poem tasks"));
        assert!(output.stdout.contains("poem brief"));
        assert!(output.stdout.contains("poem upgrade"));
        assert!(!output.stdout.contains("poem --update|--upgrade"));
        assert!(output.stdout.contains(
            "Hidden compatibility entries: bridge-kick, files, output-style, tag, version"
        ));
        assert!(!output.stdout.contains("poem bridge-kick"));
        assert!(!output.stdout.contains("poem files"));
        assert!(!output.stdout.contains("poem output-style"));
        assert!(
            !output
                .stdout
                .contains("poem output-style [plain|compact|verbose|json]")
        );
        assert!(output.stdout.contains("poem init"));
        assert!(
            output
                .stdout
                .contains("poem install [--force] [latest|stable|version]")
        );
        assert!(output.stdout.contains("poem mcp call"));
        assert!(output.stdout.contains("poem mcp read <uri> [server]"));
        assert!(output.stdout.contains("poem mcp prompt <name> [json]"));
        assert!(output.stdout.contains("poem release-notes"));
        assert!(output.stdout.contains("poem extra-usage"));
        assert!(output.stdout.contains("poem pr-comments [pr]"));
        assert!(!output.stdout.contains("poem pr_comments [pr]"));
        assert!(!output.stdout.contains("poem rate-limit-options"));
        assert!(output.stdout.contains("poem reload-plugins"));
        assert!(output.stdout.contains("poem --chrome-native-host"));
        assert!(output.stdout.contains("--debug"));
        assert!(output.stdout.contains("debug.log"));
    }

    /// 校验默认 MCP 命令不会暴露未连接 provider 的假注册表内容。
    #[test]
    fn mcp_commands_do_not_expose_fake_registry_content() {
        let mut context = CliContext::snapshot();
        let list = run_cli(CliCommand::McpList, &mut context).unwrap();
        assert!(list.stdout.contains("mcp_servers: audit"));
        assert!(list.stdout.contains("configured_count=0"));
        assert!(list.stdout.contains("snapshot_count="));
        assert!(!list.stdout.contains("mcp_tool:"));
        assert!(!list.stdout.contains("mcp_resource:"));
        assert!(!list.stdout.contains("mcp_prompt:"));

        let tools = run_cli(CliCommand::McpTools, &mut context).unwrap();
        assert_eq!(tools.stdout, "mcp_tool: <empty>");

        let resources = run_cli(CliCommand::McpResources, &mut context).unwrap();
        assert_eq!(resources.stdout, "mcp_resource: <empty>");

        let prompts = run_cli(CliCommand::McpPrompts, &mut context).unwrap();
        assert_eq!(prompts.stdout, "mcp_prompt: <empty>");

        let read = run_cli(
            CliCommand::McpRead {
                uri: "poemai://status".to_string(),
                server: None,
            },
            &mut context,
        );
        assert!(read.is_err());

        let prompt = run_cli(
            CliCommand::McpPrompt {
                name: "review".to_string(),
                arguments_json: "{}".to_string(),
            },
            &mut context,
        );
        assert!(prompt.is_err());
    }

    /// 校验 MCP 工具调用不会命中默认假工具。
    #[test]
    fn mcp_call_rejects_unconnected_fake_tool() {
        let mut context = CliContext::snapshot();
        let output = run_cli(
            CliCommand::McpCall {
                name: "echo".to_string(),
                input_json: r#"{"value":"ok"}"#.to_string(),
            },
            &mut context,
        );
        assert!(output.is_err());

        let denied = run_cli(
            CliCommand::McpCall {
                name: "missing".to_string(),
                input_json: "{}".to_string(),
            },
            &mut context,
        );
        assert!(denied.is_err());
    }

    /// 校验 MCP call/read/prompt 拒绝缺失名称。
    #[test]
    fn mcp_commands_reject_empty_identifiers() {
        let mut context = CliContext::snapshot();
        assert!(
            run_cli(
                CliCommand::McpCall {
                    name: String::new(),
                    input_json: "{}".to_string(),
                },
                &mut context,
            )
            .is_err()
        );
        assert!(
            run_cli(
                CliCommand::McpRead {
                    uri: String::new(),
                    server: None,
                },
                &mut context,
            )
            .is_err()
        );
        assert!(
            run_cli(
                CliCommand::McpPrompt {
                    name: String::new(),
                    arguments_json: "{}".to_string(),
                },
                &mut context,
            )
            .is_err()
        );
    }

    /// 校验 status 命令输出只读 Status 摘要（非 fail-closed）。
    #[test]
    fn status_command_renders_read_only_settings_status_summary() {
        let mut context = CliContext::snapshot();
        let output = run_cli(CliCommand::Status, &mut context).unwrap();
        assert!(output.stdout.contains("PoemAI status (CLI read-only)"));
        assert!(output.stdout.contains("Settings defaultTab=\"Status\""));
        assert!(!output.stdout.contains("status: fail-closed"));
    }

    /// 校验 permissions 命令输出只读规则列表（非 fail-closed）。
    #[test]
    fn permissions_command_renders_read_only_permission_rule_list() {
        let mut context = CliContext::snapshot();
        let output = run_cli(CliCommand::Permissions, &mut context).unwrap();
        assert!(output.stdout.contains("PoemAI permissions"));
        assert!(output.stdout.contains("mode="));
        assert!(!output.stdout.contains("permissions: fail-closed"));
    }

    /// 校验 usage 命令输出本地 transcript 只读摘要（非 fail-closed）。
    #[test]
    fn usage_command_renders_read_only_local_usage_summary() {
        let mut context = CliContext::snapshot();
        let output = run_cli(CliCommand::Usage, &mut context).unwrap();
        assert!(output.stdout.contains("PoemAI usage (CLI read-only)"));
        assert!(output.stdout.contains("Settings Usage tab"));
        assert!(!output.stdout.contains("usage: fail-closed"));
    }

    /// 校验 memory 命令输出 MemoryFileSelector 只读视图，不伪造编辑器流程。
    #[test]
    fn memory_command_renders_read_only_selector_view() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("poem-cli-memory-{nonce}"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("POEMAI.md"), "project memory").unwrap();
        let mut context = CliContext::snapshot().with_workspace_root(root.clone());

        let output = run_cli(CliCommand::MemoryList, &mut context).unwrap();
        let message = output.stdout;
        assert!(message.contains("memory: CLI read-only MemoryFileSelector view"));
        assert!(message.contains("path=./POEMAI.md;label=Project memory"));
        assert!(message.contains("write_actions=edit-available"));
        assert!(message.contains("editor_runtime=migrated"));
        assert!(!message.contains("memory: fail-closed"));

        let _ = std::fs::remove_dir_all(root);
    }

    /// 校验 skills 命令输出 Rust runtime catalog，并明确不伪装成旧版 SkillsMenu。
    #[test]
    fn skills_command_renders_runtime_catalog_without_claiming_skills_menu() {
        let mut context = CliContext::snapshot();
        let output = run_cli(CliCommand::SkillsList, &mut context).unwrap();
        let message = output.stdout;
        assert!(message.contains("skills: read-only SkillsMenu catalog"));
        assert!(message.contains("interactive SkillsMenu"));
        assert!(message.contains("interactive_menu=not-opened"));
        assert!(message.contains("skills_total="));
        assert!(!message.contains("group: title=Bundled skills;source=bundled"));
    }

    /// 校验 tasks 命令通过当前 session 的共享 manager 创建并停止 workflow 任务。
    #[test]
    fn tasks_command_creates_lists_and_stops_session_workflow_task() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let mut context = CliContext::snapshot()
            .with_workspace_root(std::env::temp_dir().join(format!("poem-cli-tasks-{nonce}")));
        let empty = run_cli(CliCommand::TasksList, &mut context).unwrap();
        assert!(
            empty.stdout.contains("task: <empty>"),
            "expected empty marker in: {}",
            empty.stdout
        );
        let created = run_cli(
            CliCommand::TasksCreate {
                id: "task-a".to_string(),
                title: "Demo task".to_string(),
            },
            &mut context,
        )
        .unwrap();
        assert!(created.stdout.contains("task created: id=task-a"));
        let listed = run_cli(CliCommand::TasksList, &mut context).unwrap();
        assert!(listed.stdout.contains("id=task-a status=pending"));
        let stopped = run_cli(
            CliCommand::TasksStop {
                id: "task-a".to_string(),
            },
            &mut context,
        )
        .unwrap();
        assert!(stopped.stdout.contains("task stopped: id=task-a"));
        let listed = run_cli(CliCommand::TasksList, &mut context).unwrap();
        assert!(listed.stdout.contains("id=task-a status=stopped"));
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    /// 校验 login/status/logout 只管理本地 API key，不伪造 OAuth 产品认证成功。
    #[test]
    fn login_status_logout_manage_local_api_key_without_claiming_oauth() {
        let _env = test_env::lock();
        unsafe {
            std::env::remove_var("POEMAI_API_KEY");
            std::env::remove_var("ANTHROPIC_API_KEY");
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let mut context = CliContext::snapshot()
            .with_workspace_root(std::env::temp_dir().join(format!("poem-cli-auth-{nonce}")));
        let initial_status = run_cli(CliCommand::AuthStatus, &mut context).unwrap();
        assert!(initial_status.stdout.contains("logged_in=false"));
        assert!(initial_status.stdout.contains("oauth_token_present=false"));

        // OAuth 登录（无 API key）现在应该启动 OAuth 流程
        // 由于测试环境中没有浏览器，这里会失败，但不是 fail-closed
        // 测试只验证 API key 路径仍然工作

        let login = run_cli(
            CliCommand::Login {
                api_key: "sk-1234567890".to_string(),
                base_url: Some("https://api.example.test".to_string()),
                provider: Some("test-provider".to_string()),
                inference_only: false,
                manual: false,
                login_hint: None,
            },
            &mut context,
        )
        .unwrap();
        assert!(login.stdout.contains("login: local-api-key"));
        assert!(login.stdout.contains("api_key=sk-1...7890"));
        assert!(!login.stdout.contains("sk-1234567890"));
        let auth_path =
            poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
                .join("auth.tsv");
        let auth_source = std::fs::read_to_string(&auth_path).unwrap();
        assert!(auth_source.contains("api_key\tsk-1234567890"));
        assert!(auth_source.contains("base_url\thttps://api.example.test"));
        assert!(auth_source.contains("provider\ttest-provider"));

        let status = run_cli(CliCommand::AuthStatus, &mut context).unwrap();
        assert!(status.stdout.contains("logged_in=true"));
        assert!(status.stdout.contains("auth_method=api_key"));
        assert!(status.stdout.contains("api_key_source=.poemai/auth.tsv"));
        assert!(status.stdout.contains("oauth_token_present=false"));

        let logout = run_cli(CliCommand::Logout, &mut context).unwrap();
        assert!(logout.stdout.contains("logout: local"));
        assert!(logout.stdout.contains("tsv_removed=true"));
        assert!(!auth_path.exists());

        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    /// 校验非交互式查询拒绝空输入。
    #[test]
    fn query_rejects_empty_prompt() {
        let result = super::execute_from_iter(["poem", "query", " "]);
        assert!(result.is_err());
    }

    /// 校验 query 缺少真实 provider 配置时失败。
    ///
    /// 注意：使用空环境变量字典避免继承系统中的 ANTHROPIC_BASE_URL 等变量，
    /// 这些变量可能导致 `build_http_provider` 成功构建，使测试返回 Ok 而非 Err。
    #[test]
    fn query_requires_real_provider_config() {
        let _process_env = crate::test_env::lock();
        poem_config::clear_global_cache();
        let workspace = std::env::temp_dir().join(format!(
            "poem-cli-query-no-provider-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&workspace).unwrap();
        let empty_env = std::collections::BTreeMap::new();
        let result = crate::runtime::execute_with_env(
            vec![
                "poem".to_string(),
                "query".to_string(),
                "你好".to_string(),
                "--model".to_string(),
                "poem-runtime".to_string(),
                "--setting-sources".to_string(),
                String::new(),
            ],
            empty_env,
            workspace.clone(),
        );
        poem_config::clear_global_cache();
        let _ = std::fs::remove_dir_all(workspace);
        assert!(
            result.is_err(),
            "empty injected environment and empty workspace must not inherit provider config: {result:?}"
        );
    }
}

pub mod permission_presets;

pub use poem_slash::parser::split_command_args as parse_command_arguments;

pub use poem_slash::{SlashAction, SlashRuntime};

mod memos_cube_repository;
pub mod memos_cube_runtime;
pub mod memos_cube_update_runtime;
pub mod memos_cube_worker;
pub mod memos_dream_inference;
pub mod memos_dream_signals;
pub mod memos_embedding_runtime;
pub mod memos_feedback_graph_runtime;
pub mod memos_feedback_runtime;
mod memos_general_cube_runtime;
mod memos_general_vectors;
pub mod memos_hf_runtime;
pub mod memos_internal;
pub mod memos_internet_runtime;
pub mod memos_llm_factory;
mod memos_local_cube_runtime;
pub mod memos_media_fine_runtime;
pub mod memos_ollama_runtime;
pub mod memos_polardb_cube;
pub mod memos_polardb_runtime;
pub mod memos_postgres_runtime;
pub mod memos_preference_cube_runtime;
mod memos_pro_runtime;
pub mod memos_rabbitmq_runtime;
pub mod memos_rate_runtime;
pub mod memos_reranker_factory;
pub mod memos_service_runtime;
mod memos_shared_model;
pub mod memos_skill_files;
pub mod memos_skill_oss;
pub mod memos_structured_recall_runtime;
pub mod memos_tree_runtime;
pub mod memos_update_runtime;
pub mod memos_vector_recall_runtime;
pub mod memos_vllm_runtime;
/// Shared multimodal attachment routing for CLI, GUI and subagents.
pub mod multimodal;

mod android_forward;
#[path = "process_entry.rs"]
mod process_entry;
pub use process_entry::run_process_entry;

pub mod lazy_mcp;
