//! REPL 会话模块（V2）。
//!
//! 管理 Read-Eval-Print Loop 的完整交互流程，包括输入处理、
//! 斜杠命令分发和查询提交。
//! 使用 V2 消息类型（MessageItemV2、MessageRoleV2、PromptInputStateV2）。

use std::collections::HashMap;

use crate::input::{KeyCode, KeyEvent};
use crate::messages_v2::MessageRoleV2;
use crate::prompt_input_v2::PromptInputStateV2;
use crate::state::{
    DisplayMessage, PermissionRequest, PermissionResponse, StateAction, StateManager, TuiState,
};

type OnSubmitCallback = Box<dyn Fn(&str)>;

/// REPL 会话（V2）。
///
/// 管理 REPL 的完整交互流程。使用 `PromptInputStateV2` 和 V2 消息类型。
pub struct ReplSession {
    /// 状态管理器。
    state_manager: StateManager,
    /// V2 输入状态。
    input: PromptInputStateV2,
    /// 斜杠命令处理器。
    slash_handler: SlashCommandHandler,
    /// 是否正在运行。
    is_running: bool,
    /// 回调：提交查询时调用。
    on_submit: Option<OnSubmitCallback>,
}

impl ReplSession {
    /// 创建新的 REPL 会话。
    pub fn new() -> Self {
        Self {
            state_manager: StateManager::default(),
            input: PromptInputStateV2::new(false),
            slash_handler: SlashCommandHandler::new(),
            is_running: true,
            on_submit: None,
        }
    }

    /// 设置查询提交回调。
    pub fn with_submit_callback(mut self, callback: Box<dyn Fn(&str)>) -> Self {
        self.on_submit = Some(callback);
        self
    }

    /// 获取当前状态。
    pub fn state(&self) -> &TuiState {
        self.state_manager.state()
    }

    /// 获取状态管理器的可变引用。
    pub fn state_manager(&mut self) -> &mut StateManager {
        &mut self.state_manager
    }

    /// 获取输入的只读引用。
    pub fn input(&self) -> &PromptInputStateV2 {
        &self.input
    }

    /// 获取输入的可变引用。
    pub fn input_mut(&mut self) -> &mut PromptInputStateV2 {
        &mut self.input
    }

    /// 是否正在运行。
    pub fn is_running(&self) -> bool {
        self.is_running
    }

    /// 处理按键事件。
    ///
    /// `key` 是按键事件；返回值表示事件是否被消费。
    /// 使用 V2 `PromptInputStateV2::apply_key()`，提交后调用 `submit()` 清空文本。
    pub fn handle_key(&mut self, key: &KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('c') if key.modifiers.ctrl => {
                // V2: Ctrl+C 在空输入时双击触发 Cancelled 退出
                // 在有输入时清空文本
                match self.input.apply_key(key) {
                    Ok(action) => {
                        if matches!(
                            action,
                            crate::prompt_input_v2::PromptInputActionV2::Cancelled
                        ) {
                            self.quit();
                            return true;
                        }
                        // Changed = 第一次 Ctrl+C（空输入），文本已清空
                        // 或者有输入时文本被清空
                        if self.input.input.text.is_empty()
                            && self.input.pending_exit_message_key().is_some()
                        {
                            // 首次 Ctrl+C，提示再按一次；不退出
                            return true;
                        }
                        true
                    }
                    Err(_) => {
                        self.quit();
                        true
                    }
                }
            }
            KeyCode::Char('l') if key.modifiers.ctrl => {
                self.state_manager.update(StateAction::ClearMessages);
                true
            }
            _ => {
                match self.input.apply_key(key) {
                    Ok(action) => {
                        match action {
                            crate::prompt_input_v2::PromptInputActionV2::Submitted(text) => {
                                let text = text.trim().to_string();
                                if text.is_empty() {
                                    return true;
                                }

                                // V2: 调用 submit() 清空文本并保存历史
                                let _ = self.input.submit();

                                // 分发：斜杠命令或普通查询
                                if text.starts_with('/') {
                                    self.handle_slash_command(&text);
                                } else {
                                    self.handle_query(text);
                                }
                                true
                            }
                            crate::prompt_input_v2::PromptInputActionV2::Cancelled => {
                                // V2 双击 Ctrl+C 退出
                                self.quit();
                                true
                            }
                            crate::prompt_input_v2::PromptInputActionV2::Command(cmd) => {
                                // V2: 调用 submit() 清空文本并保存历史
                                let _ = self.input.submit();

                                if cmd.starts_with('/') {
                                    self.handle_slash_command(&cmd);
                                } else {
                                    self.handle_query(cmd);
                                }
                                true
                            }
                            crate::prompt_input_v2::PromptInputActionV2::Changed
                            | crate::prompt_input_v2::PromptInputActionV2::Ignored => true,
                        }
                    }
                    Err(_) => true, // 忽略错误
                }
            }
        }
    }

    /// 处理斜杠命令。
    fn handle_slash_command(&mut self, command: &str) {
        let result = self.slash_handler.execute(command);

        match result {
            CommandResult::Message(msg) => {
                self.state_manager
                    .update(StateAction::AddMessage(DisplayMessage::new(
                        MessageRoleV2::System,
                        msg,
                    )));
            }
            CommandResult::Action(action) => match action {
                CommandAction::Clear => {
                    self.state_manager.update(StateAction::ClearMessages);
                }
                CommandAction::Quit => {
                    self.quit();
                }
                CommandAction::Help => {
                    self.show_help();
                }
                CommandAction::Status => {
                    self.show_status();
                }
            },
            CommandResult::None => {}
        }
    }

    /// 处理普通查询。
    fn handle_query(&mut self, query: String) {
        // 添加用户消息
        self.state_manager
            .update(StateAction::AddMessage(DisplayMessage::user(&query)));

        // 设置加载状态
        self.state_manager.update(StateAction::SetLoading(true));
        self.state_manager
            .update(StateAction::UpdateStatus("Thinking...".to_string()));

        // 调用回调
        if let Some(ref callback) = self.on_submit {
            callback(&query);
        }
    }

    /// 添加助手回复。
    pub fn add_assistant_reply(&mut self, reply: impl Into<String>) {
        self.state_manager
            .update(StateAction::AddMessage(DisplayMessage::assistant(reply)));
        self.state_manager.update(StateAction::SetLoading(false));
        self.state_manager
            .update(StateAction::UpdateStatus("Ready".to_string()));
    }

    /// 添加系统消息。
    pub fn add_system_message(&mut self, msg: impl Into<String>) {
        self.state_manager
            .update(StateAction::AddMessage(DisplayMessage::system(msg)));
    }

    /// 添加错误消息。
    pub fn add_error_message(&mut self, msg: impl Into<String>) {
        self.state_manager
            .update(StateAction::AddMessage(DisplayMessage::error(msg)));
    }

    /// 显示权限请求。
    pub fn show_permission(&mut self, request: PermissionRequest) {
        self.state_manager
            .update(StateAction::ShowPermissionRequest(request));
    }

    /// 响应权限请求。
    pub fn respond_permission(&mut self, response: PermissionResponse) {
        self.state_manager
            .update(StateAction::RespondPermission(response));
    }

    /// 显示帮助信息。
    fn show_help(&mut self) {
        let mut lines = vec!["Available commands:".to_string()];
        let mut names: Vec<&str> = self.slash_handler.command_names();
        names.sort_unstable();
        for name in names {
            let description = self.slash_handler.command_description(name).unwrap_or("");
            lines.push(format!("/{name} - {description}"));
        }
        self.state_manager
            .update(StateAction::AddMessage(DisplayMessage::new(
                MessageRoleV2::System,
                lines.join("\n"),
            )));
    }

    /// 显示状态信息。
    fn show_status(&mut self) {
        let state = self.state_manager.state();
        let status = format!(
            "Status: {}\nMessages: {}\nTasks: {}\nLoading: {}",
            state.status_text,
            state.messages.len(),
            state.tasks.len(),
            if state.is_loading { "yes" } else { "no" }
        );
        self.state_manager
            .update(StateAction::AddMessage(DisplayMessage::new(
                MessageRoleV2::System,
                status,
            )));
    }

    /// 退出 REPL。
    fn quit(&mut self) {
        self.is_running = false;
    }
}

impl Default for ReplSession {
    fn default() -> Self {
        Self::new()
    }
}

/// 命令结果。
#[derive(Debug, Clone)]
pub enum CommandResult {
    /// 显示消息。
    Message(String),
    /// 执行动作。
    Action(CommandAction),
    /// 无输出。
    None,
}

/// 命令动作。
#[derive(Debug, Clone)]
pub enum CommandAction {
    /// 清空屏幕。
    Clear,
    /// 退出。
    Quit,
    /// 显示帮助。
    Help,
    /// 显示状态。
    Status,
}

/// 斜杠命令处理器。
///
/// 注册和分发斜杠命令。
pub struct SlashCommandHandler {
    /// 注册的命令。
    commands: HashMap<String, SlashCommandEntry>,
}

/// 斜杠命令条目。
struct SlashCommandEntry {
    /// 命令描述。
    description: String,
    /// 命令处理函数。
    handler: Box<dyn Fn(&str) -> CommandResult>,
}

impl SlashCommandHandler {
    /// 创建斜杠命令处理器。
    pub fn new() -> Self {
        let mut handler = Self {
            commands: HashMap::new(),
        };
        handler.register_defaults();
        handler
    }

    /// 注册默认命令。
    fn register_defaults(&mut self) {
        self.register(
            "help",
            "Show help",
            Box::new(|_| CommandResult::Action(CommandAction::Help)),
        );
        self.register(
            "clear",
            "Clear conversation",
            Box::new(|_| CommandResult::Action(CommandAction::Clear)),
        );
        self.register(
            "exit",
            "Exit PoemAI",
            Box::new(|_| CommandResult::Action(CommandAction::Quit)),
        );
        self.register(
            "quit",
            "Exit PoemAI",
            Box::new(|_| CommandResult::Action(CommandAction::Quit)),
        );
        self.register(
            "status",
            "Show current UI state",
            Box::new(|_| CommandResult::Action(CommandAction::Status)),
        );
        self.register(
            "model",
            "Open model picker",
            Box::new(|_| {
                CommandResult::Message(
                    "/model requires the model picker runtime; no model was changed.".to_string(),
                )
            }),
        );
        self.register(
            "tokens",
            "Show token usage",
            Box::new(|_| {
                CommandResult::Message(
                    "Token usage is unavailable until a session runtime provides usage data."
                        .to_string(),
                )
            }),
        );
        self.register(
            "doctor",
            "Run diagnostics",
            Box::new(|_| {
                CommandResult::Message(
                    "/doctor requires the diagnostics runtime; no checks were run.".to_string(),
                )
            }),
        );
    }

    /// 注册命令。
    fn register(
        &mut self,
        name: &str,
        description: &str,
        handler: Box<dyn Fn(&str) -> CommandResult>,
    ) {
        self.commands.insert(
            name.to_string(),
            SlashCommandEntry {
                description: description.to_string(),
                handler,
            },
        );
    }

    /// 执行命令。
    pub fn execute(&self, input: &str) -> CommandResult {
        let parts: Vec<&str> = input.splitn(2, ' ').collect();
        let command_name = parts[0].trim_start_matches('/');
        let args = parts.get(1).unwrap_or(&"").trim();

        if let Some(entry) = self.commands.get(command_name) {
            (entry.handler)(args)
        } else {
            CommandResult::Message(format!(
                "Unknown command: /{command_name}. Type /help for available commands."
            ))
        }
    }

    /// 获取命令列表（用于补全）。
    pub fn command_names(&self) -> Vec<&str> {
        self.commands.keys().map(|s| s.as_str()).collect()
    }

    /// 获取命令描述。
    pub fn command_description(&self, name: &str) -> Option<&str> {
        self.commands.get(name).map(|e| e.description.as_str())
    }

    /// 获取补全候选。
    pub fn get_completions(&self, prefix: &str) -> Vec<String> {
        let needle = prefix.trim_start_matches('/');
        self.commands
            .keys()
            .filter(|name| name.starts_with(needle))
            .map(|name| format!("/{name}"))
            .collect()
    }
}

impl Default for SlashCommandHandler {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 REPL 会话创建。
    #[test]
    fn repl_session_new() {
        let repl = ReplSession::new();
        assert!(repl.is_running());
        assert!(repl.state().messages.is_empty());
    }

    /// 校验 REPL 处理普通输入（V2）。
    #[test]
    fn repl_handle_input() {
        let mut repl = ReplSession::new();
        for c in "hello".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        assert_eq!(repl.input.input.text, "hello");

        // 提交
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        // V2: submit() 清空文本
        assert!(repl.input.input.text.is_empty());
        assert_eq!(repl.state().messages.len(), 1);
    }

    /// 校验 REPL 处理斜杠命令。
    #[test]
    fn repl_handle_slash_command() {
        let mut repl = ReplSession::new();
        for c in "/help".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(repl.state().messages.len(), 1);
        assert!(repl.state().messages[0].content().contains("/clear"));
        assert!(repl.state().messages[0].content().contains("/status"));
    }

    /// 校验 REPL 退出（V2: Ctrl+C 在空输入时双击触发退出）。
    #[test]
    fn repl_quit() {
        let mut repl = ReplSession::new();
        // V2: 第一次 Ctrl+C 在空输入时提示再按一次，不退出
        repl.handle_key(&KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: crate::input::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        // 第一次 Ctrl+C 不退出（提示再按一次）
        assert!(repl.is_running());
        assert_eq!(repl.input.pending_exit_message_key(), Some("Ctrl-C"));

        // 第二次 Ctrl+C 退出
        repl.handle_key(&KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: crate::input::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert!(!repl.is_running());
    }

    /// 校验 REPL 历史导航（V2）。
    #[test]
    fn repl_history_navigation() {
        let mut repl = ReplSession::new();

        // 输入并提交两条消息
        for c in "first".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        // V2: 提交后文本清空
        assert!(repl.input.input.text.is_empty());

        for c in "second".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert!(repl.input.input.text.is_empty());

        // 上箭头应该回到 second（最近一条）
        repl.handle_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(repl.input.input.text, "second");

        // 上箭头应该回到 first
        repl.handle_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(repl.input.input.text, "first");

        // 下箭头应该回到 second
        repl.handle_key(&KeyEvent::plain(KeyCode::Down));
        assert_eq!(repl.input.input.text, "second");
    }

    /// 校验 REPL 清空消息。
    #[test]
    fn repl_clear_messages() {
        let mut repl = ReplSession::new();
        for c in "test".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(repl.state().messages.len(), 1);

        // Ctrl+L 清空
        repl.handle_key(&KeyEvent {
            code: KeyCode::Char('l'),
            modifiers: crate::input::KeyModifiers {
                ctrl: true,
                alt: false,
                shift: false,
            },
            raw: String::new(),
        });
        assert!(repl.state().messages.is_empty());
    }

    /// 校验斜杠命令处理器创建。
    #[test]
    fn slash_handler_new() {
        let handler = SlashCommandHandler::new();
        assert!(!handler.command_names().is_empty());
    }

    /// 校验斜杠命令执行。
    #[test]
    fn slash_handler_execute() {
        let handler = SlashCommandHandler::new();
        let result = handler.execute("/clear");
        assert!(matches!(
            result,
            CommandResult::Action(CommandAction::Clear)
        ));
    }

    /// 校验未知命令处理。
    #[test]
    fn slash_handler_unknown_command() {
        let handler = SlashCommandHandler::new();
        let result = handler.execute("/unknown");
        match result {
            CommandResult::Message(msg) => assert!(msg.contains("Unknown command")),
            _ => panic!("应该返回消息"),
        }
    }

    /// 校验斜杠命令补全。
    #[test]
    fn slash_handler_completions() {
        let handler = SlashCommandHandler::new();
        let completions = handler.get_completions("he");
        assert!(completions.contains(&"/help".to_string()));
    }

    /// 校验斜杠命令描述。
    #[test]
    fn slash_handler_description() {
        let handler = SlashCommandHandler::new();
        assert!(handler.command_description("help").is_some());
        assert!(handler.command_description("unknown").is_none());
    }

    /// 校验 REPL 添加助手回复。
    #[test]
    fn repl_add_assistant_reply() {
        let mut repl = ReplSession::new();
        repl.add_assistant_reply("你好！");
        assert_eq!(repl.state().messages.len(), 1);
        assert_eq!(repl.state().messages[0].role(), MessageRoleV2::Assistant);
        assert!(!repl.state().is_loading);
    }

    /// 校验 REPL 添加系统消息。
    #[test]
    fn repl_add_system_message() {
        let mut repl = ReplSession::new();
        repl.add_system_message("系统通知");
        assert_eq!(repl.state().messages.len(), 1);
        assert_eq!(repl.state().messages[0].role(), MessageRoleV2::System);
        assert_eq!(repl.state().messages[0].content(), "系统通知");
    }

    /// 校验 REPL 添加错误消息。
    #[test]
    fn repl_add_error_message() {
        let mut repl = ReplSession::new();
        repl.add_error_message("发生错误");
        assert_eq!(repl.state().messages.len(), 1);
        assert_eq!(repl.state().messages[0].role(), MessageRoleV2::Error);
    }

    /// 校验 REPL 权限请求。
    #[test]
    fn repl_permission_flow() {
        let mut repl = ReplSession::new();
        let request = PermissionRequest {
            id: "req-1".to_string(),
            description: "读取文件".to_string(),
            tool_name: "read_file".to_string(),
            parameters: "/path".to_string(),
        };
        repl.show_permission(request);
        assert!(repl.state().pending_permission.is_some());

        repl.respond_permission(PermissionResponse::Allow);
        assert!(repl.state().pending_permission.is_none());
    }

    /// 校验 REPL 空输入不提交。
    #[test]
    fn repl_empty_input_no_submit() {
        let mut repl = ReplSession::new();
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert!(repl.state().messages.is_empty());
    }

    /// 校验 REPL Escape 取消输入。
    #[test]
    fn repl_escape_clears_input_for_vim_normal() {
        let mut repl = ReplSession::new();
        for c in "test".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        assert_eq!(repl.input.input.text, "test");

        // Escape 切换到普通模式（在 V2 中不清除文本）
        repl.handle_key(&KeyEvent::plain(KeyCode::Escape));
        // V2: Escape in insert mode switches to Normal mode, text is preserved
        assert_eq!(repl.input.input.text, "test");
        assert_eq!(repl.input.mode, crate::prompt_input_v2::InputMode::Normal);
    }

    /// 校验斜杠命令带参数执行。
    #[test]
    fn slash_handler_execute_with_args() {
        let handler = SlashCommandHandler::new();
        // /model 和 /tokens 是消息命令
        let result = handler.execute("/model");
        match result {
            CommandResult::Message(msg) => assert!(msg.contains("model picker runtime")),
            _ => panic!("应该返回消息"),
        }
    }

    /// 校验 /status 会输出当前 REPL 状态。
    #[test]
    fn repl_status_command_outputs_state() {
        let mut repl = ReplSession::new();
        for c in "/status".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert_eq!(repl.state().messages.len(), 1);
        assert!(repl.state().messages[0].content().contains("Status:"));
        assert!(repl.state().messages[0].content().contains("Messages: 0"));
    }

    /// 校验所有默认命令已注册。
    #[test]
    fn slash_handler_all_defaults_registered() {
        let handler = SlashCommandHandler::new();
        let names = handler.command_names();
        for cmd in &[
            "help", "clear", "exit", "quit", "status", "model", "tokens", "doctor",
        ] {
            assert!(names.contains(cmd), "缺少命令: {cmd}");
        }
    }

    /// 校验斜杠命令补空前缀匹配。
    #[test]
    fn slash_handler_completions_various_prefixes() {
        let handler = SlashCommandHandler::new();
        let cl = handler.get_completions("cl");
        assert!(cl.contains(&"/clear".to_string()));
        let ex = handler.get_completions("ex");
        assert!(ex.contains(&"/exit".to_string()));
        let empty = handler.get_completions("");
        assert!(empty.len() >= 8);
    }

    /// 校验 REPL Default 实现。
    #[test]
    fn repl_default_impl() {
        let repl = ReplSession::default();
        assert!(repl.is_running());
        assert!(repl.state().messages.is_empty());
    }

    /// 校验历史下翻到末尾清空输入（V2）。
    #[test]
    fn repl_history_down_past_end_clears() {
        let mut repl = ReplSession::new();
        for c in "only".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));

        // 上箭头恢复
        repl.handle_key(&KeyEvent::plain(KeyCode::Up));
        assert_eq!(repl.input.input.text, "only");

        // 下箭头超过末尾清空（V2: history_next 在超过末尾后清空）
        repl.handle_key(&KeyEvent::plain(KeyCode::Down));
        assert!(repl.input.input.text.is_empty());
        assert!(repl.input.history_index.is_none());
    }

    /// 校验斜杠命令 /quit 触发退出。
    #[test]
    fn slash_handler_quit_command() {
        let mut repl = ReplSession::new();
        for c in "/quit".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert!(!repl.is_running());
    }

    /// 校验斜杠命令 /exit 触发退出。
    #[test]
    fn slash_handler_exit_command() {
        let mut repl = ReplSession::new();
        for c in "/exit".chars() {
            repl.handle_key(&KeyEvent::char(c));
        }
        repl.handle_key(&KeyEvent::plain(KeyCode::Enter));
        assert!(!repl.is_running());
    }
}
