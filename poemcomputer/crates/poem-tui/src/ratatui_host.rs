//! Ratatui 生产事件循环集成。
//!
//! 提供与 `poem-core`/`poem-cli` 运行时兼容的事件循环，将 ratatui
//! 渲染与 tokio 异步运行时桥接，同时保留 `App` 的 V2 状态类型。
//!
//! ## 架构
//!
//! ```text
//! poem-cli (PoemTuiApp)
//!   ├── 业务逻辑：API 调用、工具执行、权限处理
//!   └── RatatuiHost
//!       ├── ratatui_app::App (V2 状态)
//!       ├── crossterm 事件读取 (tokio task)
//!       ├── QueryEvent 通道 (来自 core runtime)
//!       └── 渲染帧 (ratatui Terminal)
//! ```
//!
//! ## 使用方式
//!
//! ```ignore
//! let host = RatatuiHost::new(app_state);
//! host.run(|event_rx| {
//!     // 在 tokio runtime 中：
//!     // 1. 从 event_rx 接收 QueryEvent
//!     // 2. 将 QueryEvent 发送给 host
//!     // 3. host 自动更新 UI 并渲染
//! })?;
//! ```

use std::io;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use crossterm::event::{self, Event, KeyEvent, MouseEvent};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc;

use crate::app_state::AppState;
use crate::messages_v2::{MessageBlockV2, MessageItemV2, MessageRoleV2, ToolStatus};
use crate::ratatui_app::{App, RunState, SubmittedPrompt};
use crate::views::theme::Theme;
use poem_protocol::QueryEvent;

/// Ratatui 与生产运行时之间的桥接宿主。
///
/// 持有 `App` 状态和 ratatui 终端，提供：
/// - 异步事件循环（键盘/粘贴/resize + QueryEvent 通道）
/// - 同步事件循环（用于无 tokio 的场景）
/// - 事件注入接口（供 `PoemTuiApp` 转发 core 事件）
pub struct RatatuiHost {
    /// ratatui App（V2 状态）。
    pub app: App,
    /// 渲染主题。
    pub theme: Theme,
    /// 终端实例（延迟初始化）。
    terminal: Option<Terminal<CrosstermBackend<io::Stdout>>>,
    /// tick 间隔。
    tick_rate: Duration,
    /// 是否在退出时清屏。
    clear_on_exit: bool,
    /// 控制异步输入/查询转发任务退出，避免宿主销毁后继续轮询终端。
    background_tasks_stopped: Arc<AtomicBool>,
}

/// 宿主发出的事件，供外部运行时消费。
#[derive(Debug, Clone)]
pub enum HostEvent {
    /// 用户提交了文本输入。
    PromptSubmitted(String),
    /// 应用请求退出。
    QuitRequested,
    /// 终端已初始化（首次进入 raw mode 后发出）。
    TerminalReady,
    /// 强制刷新（如模型变更、配置更新后）。
    ForceRedraw,
    /// 从 core runtime 转发的查询事件。
    QueryEvent(QueryEvent),
    /// 查询事件流已关闭。
    QueryStreamClosed,
    /// 键盘事件。
    Key(KeyEvent),
    /// 粘贴事件。
    Paste(String),
    /// 终端尺寸变化。
    Resize(u16, u16),
    /// 鼠标事件。
    Mouse(MouseEvent),
}

/// 运行时注入的事件。
#[derive(Debug, Clone)]
pub enum InjectedEvent {
    /// 从 core runtime 收到的 QueryEvent。
    QueryEvent(QueryEvent),
    /// 强制刷新（如模型变更、配置更新后）。
    ForceRedraw,
    /// 外部请求退出。
    ExternalQuit,
}

impl RatatuiHost {
    /// 创建新的 RatatuiHost。
    pub fn new(app_state: AppState) -> Self {
        Self {
            app: App::with_app_state(app_state),
            theme: Theme::default(),
            terminal: None,
            tick_rate: Duration::from_millis(33), // ~30fps
            clear_on_exit: true,
            background_tasks_stopped: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 使用自定义 App 创建。
    pub fn with_app(app: App) -> Self {
        Self {
            app,
            theme: Theme::default(),
            terminal: None,
            tick_rate: Duration::from_millis(33),
            clear_on_exit: true,
            background_tasks_stopped: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 设置 tick 间隔。
    pub fn with_tick_rate(mut self, rate: Duration) -> Self {
        self.tick_rate = rate;
        self
    }

    /// 设置退出时是否清屏。
    pub fn with_clear_on_exit(mut self, clear: bool) -> Self {
        self.clear_on_exit = clear;
        self
    }

    /// 获取 App 的只读引用。
    pub fn app(&self) -> &App {
        &self.app
    }

    /// 获取 App 的可变引用。
    pub fn app_mut(&mut self) -> &mut App {
        &mut self.app
    }

    /// 注入一个 QueryEvent，更新 UI 状态。
    ///
    /// 此方法不渲染，仅更新内部状态。调用方需要在下一帧渲染时看到变化。
    pub fn inject_query_event(&mut self, event: QueryEvent) {
        self.app.apply_query_event(event);
    }

    /// 批量注入 QueryEvent。
    pub fn inject_query_events(&mut self, events: impl IntoIterator<Item = QueryEvent>) {
        self.app.apply_query_events(events);
    }

    /// 注入任意事件。
    pub fn inject(&mut self, event: &InjectedEvent) {
        match event {
            InjectedEvent::QueryEvent(qe) => self.inject_query_event(qe.clone()),
            InjectedEvent::ForceRedraw => { /* 下一帧自动重绘 */ }
            InjectedEvent::ExternalQuit => {
                self.app.state = RunState::Quit;
            }
        }
    }

    /// 将宿主事件应用到 Ratatui 状态机。
    ///
    /// 该入口用于 `run_async()` 返回的事件通道，也用于 GUI/CLI 宿主自行
    /// 驱动事件循环的场景，确保 QueryEvent 和用户输入不会分叉到两套逻辑。
    pub fn apply_host_event(&mut self, event: HostEvent) -> io::Result<Vec<SubmittedPrompt>> {
        match event {
            HostEvent::QueryEvent(query_event) => {
                self.inject_query_event(query_event);
                Ok(Vec::new())
            }
            HostEvent::Key(key) => {
                self.app.handle_key_event(key);
                Ok(self.drain_submissions())
            }
            HostEvent::Paste(text) => {
                self.app.handle_paste_event(&text);
                Ok(Vec::new())
            }
            HostEvent::Resize(width, height) => {
                self.app.handle_resize(width, height);
                if let Some(terminal) = self.terminal.as_mut() {
                    terminal.resize(ratatui::layout::Rect::new(0, 0, width, height))?;
                }
                Ok(Vec::new())
            }
            HostEvent::Mouse(mouse) => {
                self.app.handle_mouse_event(mouse);
                Ok(Vec::new())
            }
            HostEvent::PromptSubmitted(text) => {
                self.app.submit_text(text);
                Ok(self.drain_submissions())
            }
            HostEvent::QuitRequested => {
                self.app.state = RunState::Quit;
                Ok(Vec::new())
            }
            HostEvent::TerminalReady | HostEvent::ForceRedraw | HostEvent::QueryStreamClosed => {
                Ok(Vec::new())
            }
        }
    }

    /// 取出所有待提交的用户输入。
    pub fn drain_submissions(&mut self) -> Vec<SubmittedPrompt> {
        self.app.drain_submissions()
    }

    /// 应用是否应该退出。
    pub fn should_quit(&self) -> bool {
        self.app.should_quit()
    }

    // ── 同步事件循环 ──

    /// 初始化终端并运行同步事件循环。
    ///
    /// 适用于不使用 tokio 的简单场景。调用方通过回调处理提交的输入
    /// 并注入 QueryEvent。
    ///
    /// `on_submit` — 用户提交输入时调用。返回 Vec<QueryEvent> 作为
    /// 模型响应（在同步场景中通常为空，由外部处理）。
    pub fn run_sync<F>(&mut self, mut on_submit: F) -> io::Result<()>
    where
        F: FnMut(&str) -> Vec<QueryEvent>,
    {
        self.init_terminal()?;

        let result = self.run_sync_loop(&mut on_submit);

        self.restore_terminal()?;
        result
    }

    /// 同步事件循环主体。
    fn run_sync_loop<F>(&mut self, on_submit: &mut F) -> io::Result<()>
    where
        F: FnMut(&str) -> Vec<QueryEvent>,
    {
        let Some(terminal) = self.terminal.as_mut() else {
            return Err(io::Error::other("terminal is not initialized"));
        };
        let mut last_tick = std::time::Instant::now();

        loop {
            // 渲染
            self.app.draw(terminal)?;

            // 处理待提交的输入
            for submitted in self.app.drain_submissions() {
                let events = on_submit(&submitted.text);
                for event in events {
                    self.app.apply_query_event(event);
                }
            }

            // 等待事件
            let timeout = self
                .tick_rate
                .checked_sub(last_tick.elapsed())
                .unwrap_or(Duration::ZERO);

            if event::poll(timeout)? {
                match event::read()? {
                    Event::Key(key) => {
                        self.app.handle_key_event(key);
                    }
                    Event::Paste(text) => {
                        self.app.handle_paste_event(&text);
                    }
                    Event::Resize(width, height) => {
                        self.app.handle_resize(width, height);
                        terminal.resize(ratatui::layout::Rect::new(0, 0, width, height))?;
                    }
                    Event::Mouse(_) => {}
                    _ => {}
                }
            }

            if last_tick.elapsed() >= self.tick_rate {
                last_tick = std::time::Instant::now();
            }

            if self.app.should_quit() {
                break;
            }
        }

        Ok(())
    }

    // ── 异步事件循环 ──

    /// 初始化终端并运行异步事件循环。
    ///
    /// 适用于 tokio runtime 场景。通过通道接收 QueryEvent 和键盘事件。
    ///
    /// `query_rx` — 从 core runtime 接收 QueryEvent 的通道。
    /// 返回一个 `HostEvent` 通道，宿主会发出用户提交等事件。
    pub fn run_async(
        &mut self,
        mut query_rx: mpsc::UnboundedReceiver<QueryEvent>,
    ) -> io::Result<mpsc::UnboundedReceiver<HostEvent>> {
        self.init_terminal()?;
        self.background_tasks_stopped
            .store(false, Ordering::Release);

        let (host_tx, host_rx) = mpsc::unbounded_channel();

        // QueryEvent 必须被转发到宿主通道，不能静默丢弃。
        let query_tx = host_tx.clone();
        let query_stop = Arc::clone(&self.background_tasks_stopped);
        tokio::spawn(async move {
            while !query_stop.load(Ordering::Acquire) {
                let Some(query_event) = query_rx.recv().await else {
                    break;
                };
                if query_tx.send(HostEvent::QueryEvent(query_event)).is_err() {
                    return;
                }
            }
            if !query_stop.load(Ordering::Acquire) {
                let _ = query_tx.send(HostEvent::QueryStreamClosed);
            }
        });

        // 启动键盘事件读取 task
        let key_tx = host_tx.clone();
        let key_stop = Arc::clone(&self.background_tasks_stopped);
        tokio::spawn(async move {
            while !key_stop.load(Ordering::Acquire) {
                if event::poll(Duration::from_millis(50)).unwrap_or(false) {
                    if let Ok(evt) = event::read() {
                        if let Some(host_event) = HostEvent::from_crossterm_event(evt) {
                            if key_tx.send(host_event).is_err() {
                                break;
                            }
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });

        // 终端初始化事件交由外部宿主消费；外部宿主应调用 apply_host_event。
        let _ = host_tx.send(HostEvent::TerminalReady);

        Ok(host_rx)
    }

    /// 执行一帧：渲染 + 处理一个事件。
    ///
    /// 适用于由外部驱动事件循环的场景（如 `PoemTuiApp` 的 `run_loop`）。
    /// 返回 `true` 表示应该继续，`false` 表示应该退出。
    pub fn tick_once(&mut self, timeout: Duration) -> io::Result<bool> {
        let terminal = match self.terminal.as_mut() {
            Some(t) => t,
            None => return Ok(false),
        };

        // 渲染
        self.app.draw(terminal)?;

        // 处理事件
        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(key) => {
                    self.app.handle_key_event(key);
                }
                Event::Paste(text) => {
                    self.app.handle_paste_event(&text);
                }
                Event::Resize(width, height) => {
                    self.app.handle_resize(width, height);
                    terminal.resize(ratatui::layout::Rect::new(0, 0, width, height))?;
                }
                Event::Mouse(mouse) => {
                    self.app.handle_mouse_event(mouse);
                }
                _ => {}
            }
        }

        Ok(!self.app.should_quit())
    }

    /// 渲染一帧（不处理事件）。
    ///
    /// 用于从外部注入 QueryEvent 后强制刷新 UI。
    pub fn render_frame(&mut self) -> io::Result<()> {
        let terminal = match self.terminal.as_mut() {
            Some(t) => t,
            None => return Ok(()),
        };
        self.app.draw(terminal)
    }

    // ── 终端管理 ──

    /// 初始化终端（raw mode + alternate screen）。
    pub fn init_terminal(&mut self) -> io::Result<()> {
        if self.terminal.is_some() {
            return Ok(());
        }

        crossterm::terminal::enable_raw_mode()?;

        let mut stdout = io::stdout();
        crossterm::execute!(
            stdout,
            crossterm::terminal::EnterAlternateScreen,
            crossterm::event::EnableBracketedPaste
        )?;

        let backend = CrosstermBackend::new(stdout);
        let terminal = Terminal::new(backend)?;

        self.terminal = Some(terminal);
        Ok(())
    }

    /// 恢复终端到正常模式。
    pub fn restore_terminal(&mut self) -> io::Result<()> {
        self.background_tasks_stopped.store(true, Ordering::Release);
        let terminal = match self.terminal.as_mut() {
            Some(t) => t,
            None => return Ok(()),
        };

        if self.clear_on_exit {
            terminal.clear()?;
        }

        crossterm::terminal::disable_raw_mode()?;
        crossterm::execute!(
            terminal.backend_mut(),
            crossterm::event::DisableBracketedPaste,
            crossterm::terminal::LeaveAlternateScreen
        )?;
        terminal.show_cursor()?;

        self.terminal = None;
        Ok(())
    }

    /// 获取终端的只读引用（如果已初始化）。
    pub fn terminal(&self) -> Option<&Terminal<CrosstermBackend<io::Stdout>>> {
        self.terminal.as_ref()
    }

    /// 获取终端的可变引用（如果已初始化）。
    pub fn terminal_mut(&mut self) -> Option<&mut Terminal<CrosstermBackend<io::Stdout>>> {
        self.terminal.as_mut()
    }

    /// 终端是否已初始化。
    pub fn is_terminal_initialized(&self) -> bool {
        self.terminal.is_some()
    }
}

impl HostEvent {
    /// 从 crossterm 事件转换。
    fn from_crossterm_event(event: Event) -> Option<Self> {
        match event {
            Event::Key(key) => Some(HostEvent::Key(key)),
            Event::Paste(text) => Some(HostEvent::Paste(text)),
            Event::Resize(width, height) => Some(HostEvent::Resize(width, height)),
            Event::Mouse(mouse) => Some(HostEvent::Mouse(mouse)),
            Event::FocusGained => Some(HostEvent::ForceRedraw),
            Event::FocusLost => Some(HostEvent::ForceRedraw),
        }
    }
}

impl Drop for RatatuiHost {
    fn drop(&mut self) {
        self.background_tasks_stopped.store(true, Ordering::Release);
        if self.terminal.is_some() {
            let _ = self.restore_terminal();
        }
    }
}

/// 将 `QueryEvent` 转换为 V2 消息列表。
///
/// 与 `ratatui_app::query_event_to_v2_messages` 相同逻辑，
/// 但作为独立函数供外部使用。
pub fn query_event_to_v2_messages(event: &QueryEvent) -> Vec<MessageItemV2> {
    match event {
        QueryEvent::AssistantDelta { text } => {
            vec![MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Markdown(text.clone()),
            )]
        }
        QueryEvent::ToolStarted { tool_use } => {
            vec![MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: tool_use.name.clone(),
                    input_summary: None,
                    status: ToolStatus::Running,
                },
            )]
        }
        QueryEvent::ToolFinished { result } => {
            vec![MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolResult {
                    name: result.tool_use_id.as_str().to_string(),
                    content: result.content.clone(),
                    is_error: result.is_error,
                    plan_dirs: Vec::new(),
                },
            )]
        }
        QueryEvent::ToolFailed { tool_use_id, error } => {
            vec![MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolResult {
                    name: tool_use_id.as_str().to_string(),
                    content: error.clone(),
                    is_error: true,
                    plan_dirs: Vec::new(),
                },
            )]
        }
        QueryEvent::Error { message, .. } => {
            vec![MessageItemV2::new(
                MessageRoleV2::Error,
                MessageBlockV2::Error(message.clone()),
            )]
        }
        QueryEvent::ThinkingDelta { thinking } => {
            vec![MessageItemV2::new(
                MessageRoleV2::Thinking,
                MessageBlockV2::Thinking(thinking.clone()),
            )]
        }
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyModifiers, MouseEventKind};
    use poem_protocol::{SessionId, ToolUse, ToolUseId};

    fn test_app_state() -> AppState {
        AppState::new()
    }

    #[test]
    fn host_creation() {
        let host = RatatuiHost::new(test_app_state());
        assert!(!host.should_quit());
        assert!(!host.is_terminal_initialized());
    }

    #[test]
    fn host_with_custom_tick_rate() {
        let host = RatatuiHost::new(test_app_state()).with_tick_rate(Duration::from_millis(100));
        assert_eq!(host.tick_rate, Duration::from_millis(100));
    }

    #[test]
    fn host_inject_query_event() {
        let mut host = RatatuiHost::new(test_app_state());
        let session_id = SessionId::new("test-session").unwrap();

        host.inject_query_event(QueryEvent::Started {
            session_id: session_id.clone(),
        });
        assert!(host.app.status_bar.busy);

        host.inject_query_event(QueryEvent::AssistantDelta {
            text: "hello".to_string(),
        });
        assert_eq!(host.app.conversation.messages.len(), 1);
        assert_eq!(
            host.app.conversation.messages[0].role,
            MessageRoleV2::Assistant
        );

        host.inject_query_event(QueryEvent::Finished { session_id });
        assert!(!host.app.status_bar.busy);
    }

    #[test]
    fn host_inject_batch_query_events() {
        let mut host = RatatuiHost::new(test_app_state());
        let session_id = SessionId::new("test-session").unwrap();

        host.inject_query_events(vec![
            QueryEvent::Started {
                session_id: session_id.clone(),
            },
            QueryEvent::AssistantDelta {
                text: "hello".to_string(),
            },
            QueryEvent::Finished { session_id },
        ]);

        assert_eq!(host.app.conversation.messages.len(), 1);
        assert!(!host.app.status_bar.busy);
    }

    #[test]
    fn host_inject_tool_events() {
        let mut host = RatatuiHost::new(test_app_state());
        let tool_id = ToolUseId::new("tool-1").unwrap();

        host.inject_query_event(QueryEvent::ToolStarted {
            tool_use: ToolUse {
                id: tool_id.clone(),
                name: "Bash".to_string(),
                input_json: "{}".to_string(),
            },
        });
        assert!(host.app.status_bar.busy);
        assert_eq!(host.app.conversation.messages.len(), 1);
        assert_eq!(host.app.conversation.messages[0].role, MessageRoleV2::Tool);

        host.inject_query_event(QueryEvent::ToolFinished {
            result: poem_protocol::ToolResult {
                tool_use_id: tool_id,
                content: "done".to_string(),
                is_error: false,
                structured_output: None,
            },
        });
        assert!(host.app.status_bar.active_tool.is_none());
    }

    #[test]
    fn host_inject_error_event() {
        let mut host = RatatuiHost::new(test_app_state());

        host.inject_query_event(QueryEvent::Error {
            error_type: "runtime".to_string(),
            message: "something went wrong".to_string(),
        });
        assert!(!host.app.status_bar.busy);
        assert_eq!(host.app.conversation.messages.len(), 1);
        assert_eq!(host.app.conversation.messages[0].role, MessageRoleV2::Error);
    }

    #[test]
    fn host_inject_thinking_event() {
        let mut host = RatatuiHost::new(test_app_state());

        host.inject_query_event(QueryEvent::ThinkingDelta {
            thinking: "let me think...".to_string(),
        });
        assert_eq!(host.app.conversation.messages.len(), 1);
        assert_eq!(
            host.app.conversation.messages[0].role,
            MessageRoleV2::Thinking
        );
    }

    #[test]
    fn host_drain_submissions() {
        let mut host = RatatuiHost::new(test_app_state());

        // 模拟用户输入提交
        host.app.push_message(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Markdown("hello".to_string()),
        ));
        host.app.pending_submissions.push(SubmittedPrompt {
            text: "hello".to_string(),
        });

        let submissions = host.drain_submissions();
        assert_eq!(submissions.len(), 1);
        assert_eq!(submissions[0].text, "hello");

        // 二次 drain 应为空
        assert!(host.drain_submissions().is_empty());
    }

    #[test]
    fn host_event_application_uses_shared_state_machine() {
        let mut host = RatatuiHost::new(test_app_state());

        let submitted = host
            .apply_host_event(HostEvent::PromptSubmitted("hello".to_string()))
            .unwrap();
        assert_eq!(
            submitted,
            vec![SubmittedPrompt {
                text: "hello".to_string(),
            }]
        );
        assert_eq!(host.app.input.text(), "");
        assert_eq!(host.app.conversation.messages.len(), 1);
        assert!(host.app.status_bar.busy);

        host.apply_host_event(HostEvent::Paste("draft".to_string()))
            .unwrap();
        assert_eq!(host.app.input.text(), "draft");

        host.apply_host_event(HostEvent::QueryEvent(QueryEvent::Error {
            error_type: "runtime".to_string(),
            message: "failed".to_string(),
        }))
        .unwrap();
        assert_eq!(host.app.conversation.messages.len(), 2);
        assert_eq!(host.app.status_bar.error.as_deref(), Some("failed"));
    }

    #[test]
    fn host_event_conversion_preserves_terminal_input_events() {
        let resize = HostEvent::from_crossterm_event(Event::Resize(120, 40));
        assert!(matches!(resize, Some(HostEvent::Resize(120, 40))));

        let mouse = HostEvent::from_crossterm_event(Event::Mouse(crossterm::event::MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        }));
        assert!(matches!(mouse, Some(HostEvent::Mouse(_))));

        assert!(matches!(
            HostEvent::from_crossterm_event(Event::FocusGained),
            Some(HostEvent::ForceRedraw)
        ));
    }

    #[test]
    fn host_inject_external_quit() {
        let mut host = RatatuiHost::new(test_app_state());
        assert!(!host.should_quit());

        host.inject(&InjectedEvent::ExternalQuit);
        assert!(host.should_quit());
    }

    #[test]
    fn host_inject_force_redraw() {
        let mut host = RatatuiHost::new(test_app_state());
        // ForceRedraw 不改变状态，仅标记需要重绘
        host.inject(&InjectedEvent::ForceRedraw);
        assert!(!host.should_quit());
    }

    #[test]
    fn query_event_to_v2_messages_usage() {
        let event = QueryEvent::AssistantDelta {
            text: "hello".to_string(),
        };
        let msgs = query_event_to_v2_messages(&event);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, MessageRoleV2::Assistant);
    }

    #[test]
    fn host_usage_event() {
        let mut host = RatatuiHost::new(test_app_state());

        host.inject_query_event(QueryEvent::Usage {
            input_tokens: 100,
            output_tokens: 50,
        });
        assert_eq!(host.app.status_bar.token_usage, "100 in / 50 out");
    }

    #[test]
    fn host_drop_restores_terminal() {
        // 在没有初始化终端时，Drop 不应 panic
        let host = RatatuiHost::new(test_app_state());
        drop(host);
    }
}
