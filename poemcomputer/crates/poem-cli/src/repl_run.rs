//! REPL 运行入口。
//!
//! 将 poem-tui 的 ReplSession 连接到 CLI 运行时，
//! 提供轻量级 REPL 交互模式。

use crate::CliContext;
use poem_i18n::{t, t_with_params};
use poem_tui::repl::{CommandAction, CommandResult, ReplSession};

/// REPL 运行配置。
///
/// 控制 REPL 会话的行为参数。
#[derive(Debug, Clone)]
pub struct ReplConfig {
    /// 是否显示欢迎消息。
    pub show_welcome: bool,
    /// 初始状态消息。
    pub initial_status: String,
    /// 最大历史条数。
    pub max_history: usize,
}

impl Default for ReplConfig {
    /// 默认 REPL 配置。
    fn default() -> Self {
        Self {
            show_welcome: true,
            initial_status: t("repl.statusReady"),
            max_history: 1000,
        }
    }
}

/// REPL 运行结果。
#[derive(Debug, Clone)]
pub struct ReplResult {
    /// 退出原因。
    pub exit_reason: ExitReason,
    /// 处理的输入总数。
    pub total_inputs: usize,
    /// 处理的命令总数。
    pub total_commands: usize,
}

/// 退出原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExitReason {
    /// 用户主动退出。
    UserQuit,
    /// Ctrl+C 中断。
    Interrupted,
    /// 执行 /clear 后继续。
    Cleared,
}

/// 创建带 CLI 上下文的 REPL 会话。
///
/// `context` 是 CLI 运行上下文；`config` 是 REPL 配置。
/// 返回值预注册了 CLI 特有的斜杠命令。
pub fn create_repl_session(context: &CliContext, config: &ReplConfig) -> ReplSession {
    let mut session = ReplSession::new();

    // 注册 CLI 特有命令
    let model_name = context
        .runtime_config
        .project
        .api
        .model
        .as_deref()
        .unwrap_or("unknown");

    // 更新状态栏显示模型名
    session
        .state_manager()
        .update(poem_tui::state::StateAction::UpdateStatus(t_with_params(
            "repl.statusBarModel",
            &[
                ("model_name", model_name),
                ("status", &config.initial_status),
            ],
        )));

    session
}

/// 渲染 REPL 启动欢迎消息。
///
/// `config` 是 REPL 配置；返回值是欢迎文本行。
pub fn render_welcome_message(config: &ReplConfig) -> Vec<String> {
    if !config.show_welcome {
        return Vec::new();
    }
    vec![t("repl.welcomeTitle"), t("repl.welcomeHelp")]
}

/// 渲染命令执行结果。
///
/// `result` 是命令执行结果；返回值是可显示文本。
pub fn render_command_result(result: &CommandResult) -> Option<String> {
    match result {
        CommandResult::Message(msg) => Some(msg.clone()),
        CommandResult::Action(action) => match action {
            CommandAction::Help => Some(render_help_text()),
            CommandAction::Status => Some(t("repl.statusRunning")),
            CommandAction::Clear => None,
            CommandAction::Quit => None,
        },
        CommandResult::None => None,
    }
}

/// 渲染帮助文本。
fn render_help_text() -> String {
    let lines = vec![
        t("repl.helpTitle"),
        t("repl.helpHelp"),
        t("repl.helpClear"),
        t("repl.helpExit"),
        t("repl.helpQuit"),
        t("repl.helpStatus"),
        t("repl.helpModel"),
        t("repl.helpTokens"),
        t("repl.helpDoctor"),
    ];
    lines.join("\n")
}

/// 渲染退出消息。
///
/// `reason` 是退出原因；`result` 是运行结果。
pub fn render_exit_message(reason: &ExitReason, result: &ReplResult) -> String {
    match reason {
        ExitReason::UserQuit => t_with_params(
            "repl.exitUserQuit",
            &[("count", &result.total_inputs.to_string())],
        ),
        ExitReason::Interrupted => t("repl.exitInterrupted"),
        ExitReason::Cleared => t("repl.exitCleared"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 REPL 配置默认值。
    #[test]
    fn repl_config_default() {
        let config = ReplConfig::default();
        assert!(config.show_welcome);
        assert_eq!(config.initial_status, t("repl.statusReady"));
        assert_eq!(config.max_history, 1000);
    }

    /// 校验创建 REPL 会话。
    #[test]
    fn create_repl_session_works() {
        let context = CliContext::snapshot();
        let config = ReplConfig::default();
        let session = create_repl_session(&context, &config);
        assert!(session.is_running());
    }

    /// 校验欢迎消息渲染。
    #[test]
    fn render_welcome_message_enabled() {
        let config = ReplConfig::default();
        let msgs = render_welcome_message(&config);
        assert_eq!(msgs.len(), 2);
        assert!(msgs[0].contains("PoemAI"));
    }

    /// 校验欢迎消息禁用。
    #[test]
    fn render_welcome_message_disabled() {
        let config = ReplConfig {
            show_welcome: false,
            ..Default::default()
        };
        let msgs = render_welcome_message(&config);
        assert!(msgs.is_empty());
    }

    /// 校验命令结果渲染 - 消息。
    #[test]
    fn render_command_result_message() {
        let result = CommandResult::Message("测试消息".to_string());
        let text = render_command_result(&result);
        assert_eq!(text.as_deref(), Some("测试消息"));
    }

    /// 校验命令结果渲染 - 帮助。
    #[test]
    fn render_command_result_help() {
        let result = CommandResult::Action(CommandAction::Help);
        let text = render_command_result(&result);
        assert!(text.unwrap().contains(&t("repl.helpTitle")));
    }

    /// 校验命令结果渲染 - 状态。
    #[test]
    fn render_command_result_status() {
        let result = CommandResult::Action(CommandAction::Status);
        let text = render_command_result(&result);
        assert!(text.unwrap().contains(&t("repl.statusRunning")));
    }

    /// 校验命令结果渲染 - 清空/退出。
    #[test]
    fn render_command_result_clear_quit() {
        assert!(render_command_result(&CommandResult::Action(CommandAction::Clear)).is_none());
        assert!(render_command_result(&CommandResult::Action(CommandAction::Quit)).is_none());
        assert!(render_command_result(&CommandResult::None).is_none());
    }

    /// 校验帮助文本包含所有命令。
    #[test]
    fn help_text_contains_all_commands() {
        let text = render_help_text();
        for cmd in &[
            "/help", "/clear", "/exit", "/quit", "/status", "/model", "/tokens", "/doctor",
        ] {
            assert!(text.contains(cmd), "帮助缺少命令: {cmd}");
        }
    }

    /// 校验退出消息渲染。
    #[test]
    fn render_exit_message_variants() {
        let result = ReplResult {
            exit_reason: ExitReason::UserQuit,
            total_inputs: 5,
            total_commands: 2,
        };
        let msg = render_exit_message(&ExitReason::UserQuit, &result);
        assert!(msg.contains("5"));

        let msg = render_exit_message(&ExitReason::Interrupted, &result);
        assert_eq!(msg, t("repl.exitInterrupted"));
    }

    /// 校验 ReplResult 构造。
    #[test]
    fn repl_result_construction() {
        let result = ReplResult {
            exit_reason: ExitReason::UserQuit,
            total_inputs: 10,
            total_commands: 3,
        };
        assert_eq!(result.total_inputs, 10);
        assert_eq!(result.total_commands, 3);
        assert_eq!(result.exit_reason, ExitReason::UserQuit);
    }

    /// 校验 ExitReason 相等性。
    #[test]
    fn exit_reason_equality() {
        assert_eq!(ExitReason::UserQuit, ExitReason::UserQuit);
        assert_ne!(ExitReason::UserQuit, ExitReason::Interrupted);
        assert_ne!(ExitReason::Interrupted, ExitReason::Cleared);
    }
}
