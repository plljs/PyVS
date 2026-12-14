//! 主 Ratatui 应用。
//!
//! 提供 `App` 结构体、布局管理和异步事件循环，
//! 使用 ratatui + crossterm + tokio。
//!
//! 使用 V2 状态类型（`MessageItemV2`、`PromptInputStateV2`）。

use std::io;
use std::time::Duration;

use crossterm::event::{
    self, Event, KeyCode, KeyEvent as CrosstermKey, KeyModifiers, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};

use crate::app_state::AppState;
use crate::input::{self, TextInputAction};
use crate::messages_v2::{MessageBlockV2, MessageItemV2, MessageRoleV2, ToolStatus};
use crate::views::conversation::ConversationView;
use crate::views::input::InputView;
use crate::views::sidebar::Sidebar;
use crate::views::status_bar::StatusBar;
use crate::views::theme::Theme;
use poem_i18n::{I18nCatalog, get_language};
use poem_protocol::QueryEvent;
/// 应用运行状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunState {
    /// 应用正在运行。
    Running,
    /// 应用应该退出。
    Quit,
}

/// 已提交但尚未交给 core 的用户输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmittedPrompt {
    /// 提交的原始文本。
    pub text: String,
}

/// 主 TUI 应用。
#[derive(Debug)]
pub struct App {
    /// 当前运行状态。
    pub state: RunState,
    /// 应用状态（模型、令牌等）。
    pub app_state: AppState,
    /// 对话视图（V2）。
    pub conversation: ConversationView,
    /// 输入视图（V2）。
    pub input: InputView,
    /// 状态栏。
    pub status_bar: StatusBar,
    /// 侧边栏。
    pub sidebar: Sidebar,
    /// 主题。
    pub theme: Theme,
    /// 待外部 core runtime 消费的提交队列。
    pub pending_submissions: Vec<SubmittedPrompt>,
}

impl App {
    /// 创建新应用。
    pub fn new() -> Self {
        Self {
            state: RunState::Running,
            app_state: AppState::new(),
            conversation: ConversationView::new(),
            input: InputView::new(),
            status_bar: StatusBar::default(),
            sidebar: Sidebar::new(),
            theme: Theme::default(),
            pending_submissions: Vec::new(),
        }
    }

    /// 使用现有应用状态创建。
    pub fn with_app_state(app_state: AppState) -> Self {
        Self {
            state: RunState::Running,
            status_bar: StatusBar::from_app_state(&app_state),
            app_state,
            conversation: ConversationView::new(),
            input: InputView::new(),
            sidebar: Sidebar::new(),
            theme: Theme::default(),
            pending_submissions: Vec::new(),
        }
    }

    /// 向对话添加消息（V2）。
    pub fn push_message(&mut self, message: MessageItemV2) {
        self.conversation.push_message(message);
    }

    /// 取出并清空已提交输入。
    ///
    /// 调用方通常会把这些输入提交给 `poem-core`，再通过 `apply_query_event` 回灌事件。
    pub fn drain_submissions(&mut self) -> Vec<SubmittedPrompt> {
        std::mem::take(&mut self.pending_submissions)
    }

    /// 应用 core 查询事件。
    ///
    /// 该方法只更新 UI 状态，不直接调用模型、工具或 session 持久化。
    /// 将 `QueryEvent` 转换为 V2 消息类型。
    pub fn apply_query_event(&mut self, event: QueryEvent) {
        match &event {
            QueryEvent::Started { .. } => {
                self.status_bar.busy = true;
                self.status_bar.error = None;
            }
            QueryEvent::ToolStarted { tool_use } => {
                self.status_bar.busy = true;
                self.status_bar.active_tool = Some(tool_use.name.clone());
            }
            QueryEvent::ToolFinished { .. } | QueryEvent::ToolFailed { .. } => {
                self.status_bar.active_tool = None;
            }
            QueryEvent::Usage {
                input_tokens,
                output_tokens,
            } => {
                self.status_bar.token_usage = format!("{input_tokens} in / {output_tokens} out");
            }
            QueryEvent::Error { message, .. } => {
                self.status_bar.busy = false;
                self.status_bar.active_tool = None;
                self.status_bar.error = Some(message.clone());
            }
            QueryEvent::Finished { .. } => {
                self.status_bar.busy = false;
                self.status_bar.active_tool = None;
            }
            _ => {}
        }

        for message in query_event_to_v2_messages(&event) {
            self.push_message(message);
        }
    }

    /// 批量应用 core 查询事件。
    pub fn apply_query_events(&mut self, events: impl IntoIterator<Item = QueryEvent>) {
        for event in events {
            self.apply_query_event(event);
        }
    }

    /// 处理 crossterm 键盘事件。
    pub fn handle_key_event(&mut self, key: CrosstermKey) -> RunState {
        // 全局快捷键优先
        match (key.code, key.modifiers) {
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
                self.state = RunState::Quit;
                return self.state;
            }
            (KeyCode::Char('b'), KeyModifiers::CONTROL) => {
                self.sidebar.toggle();
                return self.state;
            }
            (KeyCode::Char('j'), KeyModifiers::CONTROL) => {
                self.conversation.scroll_down(1);
                return self.state;
            }
            (KeyCode::Char('k'), KeyModifiers::CONTROL) => {
                self.conversation.scroll_up(1);
                return self.state;
            }
            (KeyCode::Tab, _) => {
                if self.sidebar.visible {
                    self.sidebar.next_mode();
                    return self.state;
                }
            }
            _ => {}
        }

        // 路由到输入视图
        let internal_key = crossterm_to_internal_key(key);
        let action = self.input.handle_key(&internal_key);

        match action {
            TextInputAction::Submitted(text) => {
                self.submit_text(text);
            }
            TextInputAction::Cancelled => {
                // 如果在普通模式下，不执行特殊操作；如果在插入模式下，已清除
            }
            _ => {}
        }

        self.state
    }

    /// 将外部宿主提交的文本送入同一提交队列。
    ///
    /// GUI、旧 TUI 和新版 Ratatui TUI 都通过该方法生成用户消息和
    /// `SubmittedPrompt`，避免外部宿主自行拼装状态造成 transcript/UI 分叉。
    pub fn submit_text(&mut self, text: String) {
        if text.trim().is_empty() {
            return;
        }

        self.push_message(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Markdown(text.clone()),
        ));
        self.pending_submissions.push(SubmittedPrompt { text });
        self.status_bar.busy = true;
    }

    /// 处理括号粘贴事件。
    pub fn handle_paste_event(&mut self, text: &str) -> RunState {
        for ch in text.chars() {
            self.input.handle_key(&crate::input::KeyEvent::char(ch));
        }
        self.state
    }

    /// 处理 Ratatui 鼠标事件。
    ///
    /// 当前新版视图没有独立 hit-test 状态，因此先将滚轮接入会话滚动；
    /// 点击输入区/会话区的精细命中仍由旧 TUI dock 逻辑负责，不在此处
    /// 伪造坐标语义。
    pub fn handle_mouse_event(&mut self, event: MouseEvent) -> RunState {
        match event.kind {
            MouseEventKind::ScrollUp => self.conversation.scroll_up(3),
            MouseEventKind::ScrollDown => self.conversation.scroll_down(3),
            _ => {}
        }
        self.state
    }

    /// 处理窗口大小调整事件。
    pub fn handle_resize(&mut self, _width: u16, _height: u16) {
        // 布局在每帧自动重新计算
    }

    /// 为给定区域构建布局块。
    pub fn layout_chunks(&self, area: Rect) -> Vec<Rect> {
        if self.sidebar.visible {
            let horizontal = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(self.sidebar.width), Constraint::Min(0)])
                .split(area);

            let right = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(3),    // 对话
                    Constraint::Length(3), // 输入
                    Constraint::Length(1), // 状态栏
                ])
                .split(horizontal[1]);

            // 返回：侧边栏、对话、输入、状态栏
            vec![horizontal[0], right[0], right[1], right[2]]
        } else {
            let chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Min(3),    // 对话
                    Constraint::Length(3), // 输入
                    Constraint::Length(1), // 状态栏
                ])
                .split(area);

            // 返回：空矩形（无侧边栏）、对话、输入、状态栏
            vec![Rect::new(0, 0, 0, 0), chunks[0], chunks[1], chunks[2]]
        }
    }

    /// 将应用绘制到终端。
    pub fn draw(&self, terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
        let theme = &self.theme;

        terminal.draw(|frame| {
            let area = frame.area();
            let chunks = self.layout_chunks(area);

            // 侧边栏（如果可见）
            if self.sidebar.visible {
                self.sidebar
                    .render_widget(chunks[0], frame.buffer_mut(), theme);
            }

            // 对话
            let catalog = I18nCatalog::builtin();
            let count = self.conversation.messages.len().to_string();
            let title = catalog.t_with_params(
                get_language(),
                "tui.conversation.messages",
                &[("count", &count)],
            );
            self.conversation
                .render_widget(chunks[1], frame.buffer_mut(), theme, &title);

            // 输入
            self.input
                .render_widget(chunks[2], frame.buffer_mut(), theme);

            // 状态栏
            self.status_bar
                .render_widget(chunks[3], frame.buffer_mut(), theme);
        })?;

        Ok(())
    }

    /// 应用是否应该退出。
    pub fn should_quit(&self) -> bool {
        self.state == RunState::Quit
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}

/// 将 `QueryEvent` 转换为 V2 消息列表。
///
/// 这是 `messages::query_events_to_messages` 的 V2 版本，
/// 将协议事件映射到 `MessageItemV2` 和 `MessageBlockV2`。
fn query_event_to_v2_messages(event: &QueryEvent) -> Vec<MessageItemV2> {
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
        // 其他事件不产生可见消息
        _ => Vec::new(),
    }
}

/// 将 crossterm 键盘事件转换为我们的内部键盘事件。
fn crossterm_to_internal_key(key: CrosstermKey) -> input::KeyEvent {
    let code = match key.code {
        KeyCode::Char(c) => input::KeyCode::Char(c),
        KeyCode::Enter => input::KeyCode::Enter,
        KeyCode::Esc => input::KeyCode::Escape,
        KeyCode::Backspace => input::KeyCode::Backspace,
        KeyCode::Delete => input::KeyCode::Delete,
        KeyCode::Left => input::KeyCode::Left,
        KeyCode::Right => input::KeyCode::Right,
        KeyCode::Up => input::KeyCode::Up,
        KeyCode::Down => input::KeyCode::Down,
        KeyCode::Home => input::KeyCode::Home,
        KeyCode::End => input::KeyCode::End,
        KeyCode::PageUp => input::KeyCode::PageUp,
        KeyCode::PageDown => input::KeyCode::PageDown,
        KeyCode::Tab => input::KeyCode::Tab,
        KeyCode::BackTab => input::KeyCode::Tab,
        _ => input::KeyCode::Char('?'),
    };

    let modifiers = input::KeyModifiers {
        ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
        alt: key.modifiers.contains(KeyModifiers::ALT),
        shift: key.modifiers.contains(KeyModifiers::SHIFT),
    };

    input::KeyEvent {
        code,
        modifiers,
        raw: String::new(),
    }
}

/// 初始化终端以进行 ratatui 渲染。
pub fn init_terminal() -> io::Result<Terminal<CrosstermBackend<io::Stdout>>> {
    crossterm::terminal::enable_raw_mode()?;
    let stdout = io::stdout();
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;
    terminal.clear()?;
    Ok(terminal)
}

/// 将终端恢复到正常模式。
pub fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    crossterm::terminal::disable_raw_mode()?;
    terminal.show_cursor()?;
    Ok(())
}

/// 运行应用事件循环。
///
/// 这是一个阻塞式事件循环，适合集成到 tokio 运行时中。
/// 如需完全异步的版本，请使用 `run_async`。
pub fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    tick_rate: Duration,
) -> io::Result<()> {
    let mut last_tick = std::time::Instant::now();

    loop {
        // 绘制
        app.draw(terminal)?;

        // 处理事件
        let timeout = tick_rate
            .checked_sub(last_tick.elapsed())
            .unwrap_or(Duration::ZERO);

        if event::poll(timeout)?
            && let Event::Key(key) = event::read()?
        {
            app.handle_key_event(key);
        }

        if last_tick.elapsed() >= tick_rate {
            last_tick = std::time::Instant::now();
            // Tick：可在此更新状态栏等
        }

        if app.should_quit() {
            break;
        }
    }

    Ok(())
}

/// 使用 tokio 通道的异步版事件循环。
///
/// 返回一个产出 crossterm 事件的接收器。
pub fn spawn_event_reader() -> tokio::sync::mpsc::Receiver<crossterm::event::Event> {
    let (tx, rx) = tokio::sync::mpsc::channel(100);

    tokio::spawn(async move {
        loop {
            if event::poll(Duration::from_millis(50)).unwrap_or(false)
                && let Ok(evt) = event::read()
                && tx.send(evt).await.is_err()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    });

    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_split_calculation() {
        let app = App::new();
        // 侧边栏隐藏时
        let area = Rect::new(0, 0, 80, 24);
        let chunks = app.layout_chunks(area);
        assert_eq!(chunks.len(), 4); // 侧边栏、对话、输入、状态栏
        // 侧边栏隐藏时应为零大小
        assert_eq!(chunks[0].width, 0);
        // 对话应占据最多空间
        assert!(chunks[1].height >= 20); // 24 - 3 - 1
        // 输入应为 3
        assert_eq!(chunks[2].height, 3);
        // 状态栏应为 1
        assert_eq!(chunks[3].height, 1);
    }

    #[test]
    fn layout_with_sidebar() {
        let mut app = App::new();
        app.sidebar.visible = true;
        app.sidebar.width = 30;

        let area = Rect::new(0, 0, 120, 24);
        let chunks = app.layout_chunks(area);
        assert_eq!(chunks[0].width, 30); // 侧边栏宽度
        assert!(chunks[1].width <= 90); // 剩余宽度
    }

    #[test]
    fn app_quit_on_ctrl_c() {
        let mut app = App::new();
        let key = CrosstermKey::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        app.handle_key_event(key);
        assert!(app.should_quit());
    }

    #[test]
    fn app_toggle_sidebar() {
        let mut app = App::new();
        assert!(!app.sidebar.visible);
        let key = CrosstermKey::new(KeyCode::Char('b'), KeyModifiers::CONTROL);
        app.handle_key_event(key);
        assert!(app.sidebar.visible);
    }

    #[test]
    fn app_submit_creates_message() {
        let mut app = App::new();
        // 输入 "hello"
        for c in "hello".chars() {
            app.handle_key_event(CrosstermKey::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(app.input.prompt_state.input.text, "hello");

        // 提交
        app.handle_key_event(CrosstermKey::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.conversation.messages.len(), 1);
        assert!(app.input.prompt_state.input.text.is_empty());
        assert_eq!(
            app.drain_submissions(),
            vec![SubmittedPrompt {
                text: "hello".to_string()
            }]
        );
    }

    #[test]
    fn app_bracketed_paste_inserts_text_into_input() {
        let mut app = App::new();

        app.handle_paste_event("hello\nworld");

        assert_eq!(app.input.prompt_state.input.text, "hello\nworld");
    }

    #[test]
    fn app_blank_submit_does_not_create_message() {
        let mut app = App::new();
        app.handle_key_event(CrosstermKey::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.conversation.messages.is_empty());
        assert!(app.drain_submissions().is_empty());

        app.handle_key_event(CrosstermKey::new(KeyCode::Char(' '), KeyModifiers::NONE));
        app.handle_key_event(CrosstermKey::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.conversation.messages.is_empty());
        assert!(app.drain_submissions().is_empty());
    }

    #[test]
    fn app_applies_query_events() {
        let mut app = App::new();
        let session_id = poem_protocol::SessionId::new("session-1").unwrap();
        app.apply_query_event(QueryEvent::Started {
            session_id: session_id.clone(),
        });
        assert!(app.status_bar.busy);

        app.apply_query_event(QueryEvent::AssistantDelta {
            text: "hello from core".to_string(),
        });
        assert_eq!(app.conversation.messages.len(), 1);

        app.apply_query_event(QueryEvent::Usage {
            input_tokens: 10,
            output_tokens: 5,
        });
        assert_eq!(app.status_bar.token_usage, "10 in / 5 out");

        app.apply_query_event(QueryEvent::Finished { session_id });
        assert!(!app.status_bar.busy);
    }

    #[test]
    fn terminal_resize_relayout() {
        let mut app = App::new();
        // 模拟窗口大小调整 —— 布局会自动重新计算
        app.handle_resize(120, 40);
        let area = Rect::new(0, 0, 120, 40);
        let chunks = app.layout_chunks(area);
        assert_eq!(chunks[2].height, 3); // 输入仍为 3
        assert_eq!(chunks[3].height, 1); // 状态栏仍为 1
    }

    #[test]
    fn event_key_dispatch() {
        let mut app = App::new();

        // 方向键不会崩溃
        app.handle_key_event(CrosstermKey::new(KeyCode::Up, KeyModifiers::NONE));
        app.handle_key_event(CrosstermKey::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key_event(CrosstermKey::new(KeyCode::Left, KeyModifiers::NONE));
        app.handle_key_event(CrosstermKey::new(KeyCode::Right, KeyModifiers::NONE));

        // Ctrl+j/k 用于滚动
        app.handle_key_event(CrosstermKey::new(KeyCode::Char('j'), KeyModifiers::CONTROL));
        app.handle_key_event(CrosstermKey::new(KeyCode::Char('k'), KeyModifiers::CONTROL));
    }

    #[test]
    fn query_event_to_v2_assistant_delta() {
        let event = QueryEvent::AssistantDelta {
            text: "hello".to_string(),
        };
        let msgs = query_event_to_v2_messages(&event);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, MessageRoleV2::Assistant);
        assert!(matches!(&msgs[0].block, MessageBlockV2::Markdown(t) if t == "hello"));
    }

    #[test]
    fn query_event_to_v2_tool_started() {
        let event = QueryEvent::ToolStarted {
            tool_use: poem_protocol::ToolUse {
                id: poem_protocol::ToolUseId::new("tool-1").unwrap(),
                name: "Bash".to_string(),
                input_json: "{}".to_string(),
            },
        };
        let msgs = query_event_to_v2_messages(&event);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, MessageRoleV2::Tool);
        assert!(
            matches!(&msgs[0].block, MessageBlockV2::ToolUse { name, status: ToolStatus::Running, .. } if name == "Bash")
        );
    }

    #[test]
    fn query_event_to_v2_error() {
        let event = QueryEvent::Error {
            error_type: "runtime".to_string(),
            message: "oops".to_string(),
        };
        let msgs = query_event_to_v2_messages(&event);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].role, MessageRoleV2::Error);
    }
}
