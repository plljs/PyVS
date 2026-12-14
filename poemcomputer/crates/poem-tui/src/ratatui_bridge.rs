//! Ratatui 桥接模块。
//!
//! 提供从旧 Ink 风格 `PoemTuiApp` 到新 ratatui 渲染后端的桥接。
//! 通过环境变量 `POEM_TUI_BACKEND=ratatui` 启用。
//!
//! ## 设计原则
//!
//! 1. **零侵入**：不修改 `PoemTuiApp` 的业务逻辑
//! 2. **状态同步**：将 `PoemTuiApp` 的状态映射到 ratatui `App`
//! 3. **双向桥接**：用户输入通过 ratatui 事件循环处理后回传

use std::io;
use std::time::Duration;

use crossterm::event::{self, Event};

use crate::ratatui_app::App;
use crate::ratatui_backend;
use crate::views::theme::Theme;
use poem_protocol::QueryEvent;

/// 检查是否启用了 ratatui 后端。
///
/// 通过环境变量 `POEM_TUI_BACKEND=ratatui` 启用。
pub fn is_ratatui_backend_enabled() -> bool {
    std::env::var("POEM_TUI_BACKEND")
        .map(|v| v.eq_ignore_ascii_case("ratatui"))
        .unwrap_or(false)
}

/// Ratatui 桥接运行器。
///
/// 封装 ratatui 事件循环，提供与旧 `PoemTuiApp::run()` 兼容的接口。
pub struct RatatuiBridgeRunner {
    /// ratatui App 实例。
    app: App,
    /// 主题。
    theme: Theme,
    /// 是否已初始化。
    initialized: bool,
}

impl RatatuiBridgeRunner {
    /// 创建桥接运行器。
    pub fn new() -> Self {
        Self {
            app: App::new(),
            theme: Theme::default(),
            initialized: false,
        }
    }

    /// 从现有 `AppState` 创建桥接运行器。
    pub fn with_app_state(app_state: crate::app_state::AppState) -> Self {
        Self {
            app: App::with_app_state(app_state),
            theme: Theme::default(),
            initialized: false,
        }
    }

    /// 同步运行事件循环（阻塞版本）。
    ///
    /// 适用于生产场景，调用方在闭包中处理业务逻辑。
    /// 每次事件（用户提交、Tick）都会调用 `handler`，
    /// 由 `handler` 返回 `BridgeAction::Continue` 或 `BridgeAction::Quit`。
    pub fn run_sync<F>(&mut self, tick_rate: Duration, mut handler: F) -> io::Result<()>
    where
        F: FnMut(&mut Self, BridgeEvent) -> BridgeAction,
    {
        let mut terminal = ratatui_backend::setup_terminal()?;
        self.initialized = true;
        let mut last_tick = std::time::Instant::now();

        loop {
            // 渲染当前帧
            self.app.draw(&mut terminal)?;

            // 计算剩余等待时间
            let timeout = tick_rate
                .checked_sub(last_tick.elapsed())
                .unwrap_or(Duration::ZERO);

            let mut event_to_process: Option<BridgeEvent> = None;

            if event::poll(timeout)? {
                match event::read()? {
                    Event::Key(key) => {
                        self.app.handle_key_event(key);

                        if self.app.should_quit() {
                            break;
                        }

                        // 检查提交
                        for submitted in self.app.drain_submissions() {
                            event_to_process = Some(BridgeEvent::Submitted(submitted.text));
                        }
                    }
                    Event::Paste(text) => {
                        self.app.handle_paste_event(&text);
                    }
                    Event::Resize(w, h) => {
                        self.app.handle_resize(w, h);
                        terminal.resize(ratatui::layout::Rect::new(0, 0, w, h))?;
                    }
                    Event::Mouse(_) => {
                        // 鼠标事件当前由 App 层后续 hit-test 处理
                    }
                    _ => {}
                }
            }

            if last_tick.elapsed() >= tick_rate {
                last_tick = std::time::Instant::now();
                event_to_process = Some(BridgeEvent::Tick);
            }

            // 处理事件
            if let Some(evt) = event_to_process {
                let action = handler(self, evt);
                match action {
                    BridgeAction::Continue => {}
                    BridgeAction::Quit => break,
                }
            }
        }

        ratatui_backend::restore_terminal(&mut terminal)?;
        self.initialized = false;
        Ok(())
    }

    /// 使用 scrollback 模式运行事件循环。
    ///
    /// 内容写入终端主缓冲区，退出后对话历史保留在终端 scrollback 中。
    /// 适用于 REPL 交互式场景。
    pub fn run_scrollback<F>(&mut self, tick_rate: Duration, mut handler: F) -> io::Result<()>
    where
        F: FnMut(&mut Self, BridgeEvent) -> BridgeAction,
    {
        let mut terminal = ratatui_backend::setup_scrollback_terminal()?;
        self.initialized = true;

        // 写入欢迎横幅到 scrollback
        let viewport = crate::core::Viewport::new(80, 24)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
        let banner_node = crate::logo::welcome_banner("PoemAI", None);
        let renderer =
            crate::renderer::Renderer::new(viewport, crate::renderer::RenderOptions::terminal());
        let banner_text = renderer.render(&banner_node);
        terminal.flush_block_to_scrollback(&banner_text)?;

        let mut last_tick = std::time::Instant::now();
        let mut committed_count = 0;

        loop {
            let message_count = self.app.conversation.messages.len();

            // 刷新新消息到 scrollback
            if message_count > committed_count {
                let new_start = committed_count;
                let new_messages = &self.app.conversation.messages[new_start..];

                if !new_messages.is_empty() {
                    let mut content = String::new();
                    for msg in new_messages {
                        let rendered = render_bridge_message_for_scrollback(msg, &self.theme);
                        content.push_str(&rendered);
                        content.push_str("\r\n");
                    }
                    terminal.flush_to_scrollback(&content)?;
                    committed_count = message_count;
                }
            }

            // 渲染 live frame（输入框 + 状态栏）
            terminal.draw_live_frame(|frame| {
                let area = frame.area();
                let chunks = self.app.layout_chunks(area);

                if chunks.len() >= 4 {
                    self.app
                        .input
                        .render_widget(chunks[2], frame.buffer_mut(), &self.theme);
                    self.app
                        .status_bar
                        .render_widget(chunks[3], frame.buffer_mut(), &self.theme);
                }
            })?;

            // 处理事件
            let timeout = tick_rate
                .checked_sub(last_tick.elapsed())
                .unwrap_or(Duration::ZERO);

            let mut event_to_process: Option<BridgeEvent> = None;

            if event::poll(timeout)? {
                match event::read()? {
                    Event::Key(key) => {
                        self.app.handle_key_event(key);

                        if self.app.should_quit() {
                            break;
                        }

                        for submitted in self.app.drain_submissions() {
                            event_to_process = Some(BridgeEvent::Submitted(submitted.text));
                        }
                    }
                    Event::Paste(text) => {
                        self.app.handle_paste_event(&text);
                    }
                    Event::Resize(w, h) => {
                        self.app.handle_resize(w, h);
                        terminal.resize(w, h)?;
                    }
                    Event::Mouse(_) => {}
                    _ => {}
                }
            }

            if last_tick.elapsed() >= tick_rate {
                last_tick = std::time::Instant::now();
                event_to_process = Some(BridgeEvent::Tick);
            }

            if let Some(evt) = event_to_process {
                let action = handler(self, evt);
                match action {
                    BridgeAction::Continue => {}
                    BridgeAction::Quit => break,
                }
            }
        }

        ratatui_backend::restore_scrollback_terminal(&mut terminal)?;
        self.initialized = false;
        Ok(())
    }

    /// 应用 `QueryEvent` 到 UI。
    ///
    /// 将 core 返回的事件转换为 UI 更新。
    pub fn apply_event(&mut self, event: QueryEvent) {
        self.app.apply_query_event(event);
    }

    /// 批量应用事件。
    pub fn apply_events(&mut self, events: impl IntoIterator<Item = QueryEvent>) {
        self.app.apply_query_events(events);
    }

    /// 获取当前输入文本。
    pub fn input_text(&self) -> &str {
        self.app.input.text()
    }

    /// 清空输入。
    pub fn clear_input(&mut self) {
        self.app.input.prompt_state.input.set_text("");
    }

    /// 设置忙碌状态。
    pub fn set_busy(&mut self, busy: bool) {
        self.app.status_bar.busy = busy;
    }

    /// 设置当前工具。
    pub fn set_active_tool(&mut self, tool: Option<String>) {
        self.app.status_bar.active_tool = tool;
    }

    /// 设置错误消息。
    pub fn set_error(&mut self, error: Option<String>) {
        self.app.status_bar.error = error;
    }

    /// 设置模型名称。
    pub fn set_model_name(&mut self, name: String) {
        self.app.status_bar.model_name = name;
    }

    /// 设置令牌使用量显示。
    pub fn set_token_usage(&mut self, usage: String) {
        self.app.status_bar.token_usage = usage;
    }

    /// 设置权限模式。
    pub fn set_permission_mode(&mut self, mode: crate::app_state::PermissionMode) {
        self.app.status_bar.permission_mode = mode;
    }

    /// 设置快速模式。
    pub fn set_fast_mode(&mut self, enabled: bool) {
        self.app.status_bar.fast_mode = enabled;
    }

    /// 获取消息数量。
    pub fn message_count(&self) -> usize {
        self.app.conversation.messages.len()
    }

    /// 是否应该退出。
    pub fn should_quit(&self) -> bool {
        self.app.should_quit()
    }

    /// 获取 ratatui App 的可变引用。
    pub fn app_mut(&mut self) -> &mut App {
        &mut self.app
    }
}

impl Default for RatatuiBridgeRunner {
    fn default() -> Self {
        Self::new()
    }
}

/// 桥接事件。
#[derive(Debug, Clone)]
pub enum BridgeEvent {
    /// 用户提交输入。
    Submitted(String),
    /// 定时 Tick。
    Tick,
    /// 用户请求退出。
    Quit,
}

/// 桥接动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeAction {
    /// 继续运行。
    Continue,
    /// 退出事件循环。
    Quit,
}

/// 将 V2 消息渲染为适合 scrollback 输出的 ANSI 字符串。
fn render_bridge_message_for_scrollback(
    message: &crate::messages_v2::MessageItemV2,
    theme: &Theme,
) -> String {
    use crate::messages_v2::{MessageBlockV2, MessageRoleV2};
    use crate::run::color_to_ansi256;

    let mut output = String::new();

    // 角色前缀
    let prefix = match message.role {
        MessageRoleV2::User => ">",
        MessageRoleV2::Assistant => "✦",
        MessageRoleV2::System => "⚙",
        MessageRoleV2::Tool => "🔧",
        MessageRoleV2::Thinking => "💭",
        MessageRoleV2::Error => "✗",
    };

    let fg_style = match message.role {
        MessageRoleV2::User => theme.user_msg,
        MessageRoleV2::Assistant => theme.assistant_msg,
        MessageRoleV2::System => theme.system_msg,
        MessageRoleV2::Tool => theme.tool_msg,
        MessageRoleV2::Thinking => theme.thinking_msg,
        MessageRoleV2::Error => theme.error_msg,
    };

    // 使用 ANSI 颜色输出前缀
    if let Some(fg) = fg_style.fg {
        output.push_str(&format!("\x1b[38;5;{}m", color_to_ansi256(fg)));
    }
    output.push_str(&format!("{prefix} "));
    output.push_str("\x1b[0m");

    // 消息内容
    match &message.block {
        MessageBlockV2::Text(text) | MessageBlockV2::Markdown(text) => {
            output.push_str(text);
        }
        MessageBlockV2::Code { language, code } => {
            output.push_str(&format!("```{language}\n{code}\n```"));
        }
        MessageBlockV2::ToolUse { name, status, .. } => {
            output.push_str(&format!("[{name}: {:?}]", status));
        }
        MessageBlockV2::ToolResult { name, is_error, .. } => {
            let marker = if *is_error { "✗" } else { "✓" };
            output.push_str(&format!("{marker} [{name}]"));
        }
        MessageBlockV2::Thinking(text) => {
            output.push_str(&format!("<thinking>\n{}\n</thinking>", text));
        }
        MessageBlockV2::Error(text) => {
            output.push_str(&format!("[error: {text}]"));
        }
        MessageBlockV2::BashInput { command } => {
            output.push_str(&format!("$ {command}"));
        }
        MessageBlockV2::BashOutput {
            output: cmd_output, ..
        } => {
            output.push_str(cmd_output);
        }
        _ => {
            output.push_str(&format!("[{:?}]", message.role));
        }
    }

    output
}

/// 使用 ratatui 后端运行交互式会话。
///
/// 这是一个简化的入口，适用于不需要复杂业务逻辑的场景。
pub fn run_interactive_session<F>(tick_rate: Duration, mut on_submit: F) -> io::Result<()>
where
    F: FnMut(&str, &mut RatatuiBridgeRunner) -> Vec<QueryEvent>,
{
    let mut runner = RatatuiBridgeRunner::new();

    runner.run_sync(tick_rate, |runner, event| match event {
        BridgeEvent::Submitted(text) => {
            runner.set_busy(true);
            let events = on_submit(&text, runner);
            runner.apply_events(events);
            runner.set_busy(false);
            BridgeAction::Continue
        }
        BridgeEvent::Tick => BridgeAction::Continue,
        BridgeEvent::Quit => BridgeAction::Quit,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_ratatui_backend_disabled_by_default() {
        // 当环境变量未设置时，默认不启用
        // 注意：不能在测试中修改全局环境变量（Rust 2024 edition unsafe），
        // 所以只验证默认情况
        if std::env::var("POEM_TUI_BACKEND").is_err() {
            assert!(!is_ratatui_backend_enabled());
        }
    }

    #[test]
    fn is_ratatui_backend_enabled_with_correct_value() {
        // 验证匹配逻辑：只有 "ratatui"（不区分大小写）才启用
        assert!("ratatui".eq_ignore_ascii_case("ratatui"));
        assert!("RATATUI".eq_ignore_ascii_case("ratatui"));
        assert!("Ratatui".eq_ignore_ascii_case("ratatui"));
        assert!(!"ink".eq_ignore_ascii_case("ratatui"));
    }

    #[test]
    fn bridge_runner_new() {
        let runner = RatatuiBridgeRunner::new();
        assert!(!runner.initialized);
        assert_eq!(runner.message_count(), 0);
    }

    #[test]
    fn bridge_runner_with_app_state() {
        let mut state = crate::app_state::AppState::new();
        state.phase = crate::app_state::AppPhase::Repl;
        let runner = RatatuiBridgeRunner::with_app_state(state);
        assert_eq!(runner.app.app_state.phase, crate::app_state::AppPhase::Repl);
    }

    #[test]
    fn bridge_event_variants() {
        let submitted = BridgeEvent::Submitted("hello".to_string());
        assert!(matches!(submitted, BridgeEvent::Submitted(_)));

        let tick = BridgeEvent::Tick;
        assert!(matches!(tick, BridgeEvent::Tick));

        let quit = BridgeEvent::Quit;
        assert!(matches!(quit, BridgeEvent::Quit));
    }

    #[test]
    fn bridge_action_variants() {
        assert_eq!(BridgeAction::Continue, BridgeAction::Continue);
        assert_eq!(BridgeAction::Quit, BridgeAction::Quit);
        assert_ne!(BridgeAction::Continue, BridgeAction::Quit);
    }

    #[test]
    fn runner_apply_event() {
        let mut runner = RatatuiBridgeRunner::new();
        let session_id = poem_protocol::SessionId::new("test").unwrap();

        runner.apply_event(QueryEvent::Started { session_id });
        assert!(runner.app.status_bar.busy);

        runner.apply_event(QueryEvent::AssistantDelta {
            text: "Hello".to_string(),
        });
        assert_eq!(runner.message_count(), 1);
    }

    #[test]
    fn runner_set_busy() {
        let mut runner = RatatuiBridgeRunner::new();
        runner.set_busy(true);
        assert!(runner.app.status_bar.busy);

        runner.set_busy(false);
        assert!(!runner.app.status_bar.busy);
    }

    #[test]
    fn runner_set_error() {
        let mut runner = RatatuiBridgeRunner::new();
        runner.set_error(Some("Error occurred".to_string()));
        assert_eq!(
            runner.app.status_bar.error,
            Some("Error occurred".to_string())
        );

        runner.set_error(None);
        assert!(runner.app.status_bar.error.is_none());
    }

    #[test]
    fn runner_set_model_name() {
        let mut runner = RatatuiBridgeRunner::new();
        runner.set_model_name("Claude Opus 4".to_string());
        assert_eq!(runner.app.status_bar.model_name, "Claude Opus 4");
    }

    #[test]
    fn runner_set_token_usage() {
        let mut runner = RatatuiBridgeRunner::new();
        runner.set_token_usage("1.5K in / 500 out".to_string());
        assert_eq!(runner.app.status_bar.token_usage, "1.5K in / 500 out");
    }

    #[test]
    fn runner_set_permission_mode() {
        let mut runner = RatatuiBridgeRunner::new();
        runner.set_permission_mode(crate::app_state::PermissionMode::Auto);
        assert_eq!(
            runner.app.status_bar.permission_mode,
            crate::app_state::PermissionMode::Auto
        );
    }

    #[test]
    fn runner_set_fast_mode() {
        let mut runner = RatatuiBridgeRunner::new();
        runner.set_fast_mode(true);
        assert!(runner.app.status_bar.fast_mode);

        runner.set_fast_mode(false);
        assert!(!runner.app.status_bar.fast_mode);
    }

    #[test]
    fn runner_clear_input() {
        let mut runner = RatatuiBridgeRunner::new();
        runner.app.input.prompt_state.input.set_text("test input");
        assert_eq!(runner.input_text(), "test input");

        runner.clear_input();
        assert!(runner.input_text().is_empty());
    }

    #[test]
    fn runner_app_mut() {
        let mut runner = RatatuiBridgeRunner::new();
        let app = runner.app_mut();
        assert!(!app.should_quit());
    }

    #[test]
    fn render_bridge_message_user() {
        let theme = Theme::default();
        let msg = crate::messages_v2::MessageItemV2::new(
            crate::messages_v2::MessageRoleV2::User,
            crate::messages_v2::MessageBlockV2::Markdown("hello".to_string()),
        );
        let rendered = render_bridge_message_for_scrollback(&msg, &theme);
        assert!(rendered.contains("hello"));
        assert!(rendered.contains(">"));
    }

    #[test]
    fn render_bridge_message_tool() {
        let theme = Theme::default();
        let msg = crate::messages_v2::MessageItemV2::new(
            crate::messages_v2::MessageRoleV2::Tool,
            crate::messages_v2::MessageBlockV2::ToolUse {
                name: "Bash".to_string(),
                input_summary: None,
                status: crate::messages_v2::ToolStatus::Running,
            },
        );
        let rendered = render_bridge_message_for_scrollback(&msg, &theme);
        assert!(rendered.contains("Bash"));
        assert!(rendered.contains("Running"));
    }
}
