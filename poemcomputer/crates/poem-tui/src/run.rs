//! 顶层 TUI 运行函数。
//!
//! 组合终端后端、事件循环、状态更新和视图渲染。
//! 提供同步 `run()` 和 async `run_async()` 两个入口。
//!
//! 支持两种模式：
//! - **alternate screen**（默认）：标准 ratatui 全屏 UI
//! - **scrollback**：内容写入终端主缓冲区，保留对话历史

use std::io;
use std::time::Duration;

use crossterm::event::{self, Event};
use ratatui::Terminal;

use crate::ratatui_app::App;
use crate::ratatui_backend;
use crate::ratatui_scrollback::ScrollbackTerminal;

/// TUI 运行配置。
#[derive(Debug, Clone)]
pub struct RunConfig {
    /// Tick 间隔（控制刷新频率）。
    pub tick_rate: Duration,
    /// 是否在退出时清屏。
    pub clear_on_exit: bool,
    /// 如果为 true，使用 scrollback 模式（主终端缓冲区）。
    /// 如果为 false，使用 alternate screen（标准 ratatui）。
    pub scrollback_mode: bool,
}

impl Default for RunConfig {
    fn default() -> Self {
        Self {
            tick_rate: Duration::from_millis(50),
            clear_on_exit: true,
            scrollback_mode: false,
        }
    }
}

/// 同步运行 TUI 应用（alternate screen 模式）。
///
/// 初始化终端 → 进入事件循环 → 恢复终端。
/// `app` 是应用状态；`config` 是运行配置。
/// 返回值在正常退出时为 Ok，终端错误时为 Err。
pub fn run(app: &mut App, config: RunConfig) -> io::Result<()> {
    if config.scrollback_mode {
        return run_scrollback(app, config);
    }

    let mut terminal = ratatui_backend::setup_terminal()?;
    let result = run_event_loop(&mut terminal, app, config.tick_rate);
    if config.clear_on_exit {
        terminal.clear()?;
    }
    ratatui_backend::restore_terminal(&mut terminal)?;
    result
}

/// 同步运行 TUI 应用（scrollback 模式）。
///
/// 内容写入终端主缓冲区，退出后对话历史保留在终端 scrollback 中。
/// 适用于 REPL 交互式场景。
pub fn run_scrollback(app: &mut App, config: RunConfig) -> io::Result<()> {
    let mut terminal = ratatui_backend::setup_scrollback_terminal()?;

    // 写入欢迎横幅到 scrollback
    let viewport = crate::core::Viewport::new(80, 24)
        .map_err(|e| io::Error::new(io::ErrorKind::Other, e.to_string()))?;
    let banner_node = crate::logo::welcome_banner("PoemAI", None);
    let renderer =
        crate::renderer::Renderer::new(viewport, crate::renderer::RenderOptions::terminal());
    let banner_text = renderer.render(&banner_node);
    terminal.flush_block_to_scrollback(&banner_text)?;

    let result = run_scrollback_event_loop(&mut terminal, app, config.tick_rate);

    ratatui_backend::restore_scrollback_terminal(&mut terminal)?;
    result
}

/// 运行事件循环（alternate screen 模式）。
///
/// `terminal` 是 ratatui terminal；`app` 是应用状态；`tick_rate` 是刷新间隔。
/// 循环会处理键盘事件、定时刷新和退出条件。
fn run_event_loop(
    terminal: &mut Terminal<ratatui::backend::CrosstermBackend<io::Stdout>>,
    app: &mut App,
    tick_rate: Duration,
) -> io::Result<()> {
    let mut last_tick = std::time::Instant::now();

    loop {
        // 渲染当前帧
        app.draw(terminal)?;

        // 计算剩余等待时间
        let timeout = tick_rate
            .checked_sub(last_tick.elapsed())
            .unwrap_or(Duration::ZERO);

        // 轮询事件
        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(key) => {
                    app.handle_key_event(key);
                }
                Event::Paste(text) => {
                    app.handle_paste_event(&text);
                }
                Event::Resize(width, height) => {
                    app.handle_resize(width, height);
                    terminal.resize(ratatui::layout::Rect::new(0, 0, width, height))?;
                }
                Event::Mouse(_) => {
                    // 鼠标事件当前由 App 层后续 hit-test 处理；这里先消费以避免阻塞事件队列。
                }
                _ => {}
            }
        }

        // 定时 tick（用于状态栏更新等）
        if last_tick.elapsed() >= tick_rate {
            last_tick = std::time::Instant::now();
        }

        // 检查退出条件
        if app.should_quit() {
            break;
        }
    }

    Ok(())
}

/// 运行事件循环（scrollback 模式）。
///
/// 与 alternate screen 版本类似，但：
/// 1. 新消息刷新到终端 scrollback（永久保留）
/// 2. live frame（输入框 + 状态栏）就地重绘
/// 3. 用户可使用终端原生滚动回看历史
fn run_scrollback_event_loop(
    terminal: &mut ScrollbackTerminal,
    app: &mut App,
    tick_rate: Duration,
) -> io::Result<()> {
    let mut last_tick = std::time::Instant::now();

    loop {
        // 1. 刷新新消息到 scrollback
        let message_count = app.conversation.messages.len();
        if message_count > terminal.committed_message_count() {
            // 渲染新消息为 ANSI 字符串
            let new_start = terminal.committed_message_count();
            let new_messages = &app.conversation.messages[new_start..];

            if !new_messages.is_empty() {
                let mut content = String::new();
                for msg in new_messages {
                    let rendered = render_message_for_scrollback(msg, &app.theme);
                    content.push_str(&rendered);
                    content.push_str("\r\n");
                }
                terminal.flush_to_scrollback(&content)?;
                terminal.set_committed_message_count(message_count);
            }
        }

        // 2. 渲染 live frame（输入框 + 状态栏）
        terminal.draw_live_frame(|frame| {
            let area = frame.area();
            let chunks = app.layout_chunks(area);

            // 只渲染 live frame 部分（输入框 + 状态栏）
            if chunks.len() >= 4 {
                app.input
                    .render_widget(chunks[2], frame.buffer_mut(), &app.theme);
                app.status_bar
                    .render_widget(chunks[3], frame.buffer_mut(), &app.theme);
            }
        })?;

        // 3. 处理事件
        let timeout = tick_rate
            .checked_sub(last_tick.elapsed())
            .unwrap_or(Duration::ZERO);

        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(key) => {
                    app.handle_key_event(key);
                }
                Event::Paste(text) => {
                    app.handle_paste_event(&text);
                }
                Event::Resize(width, height) => {
                    app.handle_resize(width, height);
                    terminal.resize(width, height)?;
                }
                Event::Mouse(_) => {}
                _ => {}
            }
        }

        if last_tick.elapsed() >= tick_rate {
            last_tick = std::time::Instant::now();
        }

        if app.should_quit() {
            break;
        }
    }

    Ok(())
}

/// 将 V2 消息渲染为适合 scrollback 输出的 ANSI 字符串。
fn render_message_for_scrollback(
    message: &crate::messages_v2::MessageItemV2,
    theme: &crate::views::theme::Theme,
) -> String {
    let mut output = String::new();

    // 角色前缀
    let prefix = match message.role {
        crate::messages_v2::MessageRoleV2::User => ">",
        crate::messages_v2::MessageRoleV2::Assistant => "✦",
        crate::messages_v2::MessageRoleV2::System => "⚙",
        crate::messages_v2::MessageRoleV2::Tool => "🔧",
        crate::messages_v2::MessageRoleV2::Thinking => "💭",
        crate::messages_v2::MessageRoleV2::Error => "✗",
    };

    let fg_style = match message.role {
        crate::messages_v2::MessageRoleV2::User => theme.user_msg,
        crate::messages_v2::MessageRoleV2::Assistant => theme.assistant_msg,
        crate::messages_v2::MessageRoleV2::System => theme.system_msg,
        crate::messages_v2::MessageRoleV2::Tool => theme.tool_msg,
        crate::messages_v2::MessageRoleV2::Thinking => theme.thinking_msg,
        crate::messages_v2::MessageRoleV2::Error => theme.error_msg,
    };

    // 使用 ANSI 颜色输出前缀
    if let Some(fg) = fg_style.fg {
        output.push_str(&format!("\x1b[38;5;{}m", color_to_ansi256(fg)));
    }
    output.push_str(&format!("{prefix} "));
    output.push_str("\x1b[0m");

    // 消息内容
    match &message.block {
        crate::messages_v2::MessageBlockV2::Text(text)
        | crate::messages_v2::MessageBlockV2::Markdown(text) => {
            output.push_str(text);
        }
        crate::messages_v2::MessageBlockV2::Code { language, code } => {
            output.push_str(&format!("```{language}\n{code}\n```"));
        }
        crate::messages_v2::MessageBlockV2::Diff {
            file_path,
            change_type,
            lines_added,
            lines_removed,
        } => {
            let type_str = match change_type {
                crate::messages_v2::DiffChangeType::Added => "added",
                crate::messages_v2::DiffChangeType::Modified => "modified",
                crate::messages_v2::DiffChangeType::Deleted => "deleted",
                crate::messages_v2::DiffChangeType::Renamed => "renamed",
            };
            output.push_str(&format!(
                "± {file_path} ({type_str}) +{lines_added} -{lines_removed}"
            ));
        }
        crate::messages_v2::MessageBlockV2::ToolUse { name, status, .. } => {
            output.push_str(&format!("[{name}: {:?}]", status));
        }
        crate::messages_v2::MessageBlockV2::ToolResult { name, is_error, .. } => {
            let marker = if *is_error { "✗" } else { "✓" };
            output.push_str(&format!("{marker} [{name}]"));
        }
        crate::messages_v2::MessageBlockV2::Thinking(text) => {
            output.push_str(&format!("<thinking>\n{}\n</thinking>", text));
        }
        crate::messages_v2::MessageBlockV2::Error(text) => {
            output.push_str(&format!("[error: {text}]"));
        }
        crate::messages_v2::MessageBlockV2::BashInput { command } => {
            output.push_str(&format!("$ {command}"));
        }
        crate::messages_v2::MessageBlockV2::BashOutput {
            output: cmd_output, ..
        } => {
            output.push_str(cmd_output);
        }
        _ => {
            // 其他类型使用 simplified 描述
            output.push_str(&format!("[{:?}]", message.role));
        }
    }

    output
}

/// 将 ratatui Color 转为 ANSI 256 色索引。
pub fn color_to_ansi256(color: ratatui::style::Color) -> u8 {
    match color {
        ratatui::style::Color::Reset => 0,
        ratatui::style::Color::Black => 0,
        ratatui::style::Color::Red => 1,
        ratatui::style::Color::Green => 2,
        ratatui::style::Color::Yellow => 3,
        ratatui::style::Color::Blue => 4,
        ratatui::style::Color::Magenta => 5,
        ratatui::style::Color::Cyan => 6,
        ratatui::style::Color::White => 7,
        ratatui::style::Color::Gray => 8,
        ratatui::style::Color::DarkGray => 8,
        ratatui::style::Color::LightRed => 9,
        ratatui::style::Color::LightGreen => 10,
        ratatui::style::Color::LightYellow => 11,
        ratatui::style::Color::LightBlue => 12,
        ratatui::style::Color::LightMagenta => 13,
        ratatui::style::Color::LightCyan => 14,
        ratatui::style::Color::Indexed(n) => n,
        ratatui::style::Color::Rgb(r, g, b) => rgb_to_ansi256_approx(r, g, b),
    }
}

/// RGB 近似到 ANSI 256 色索引。
fn rgb_to_ansi256_approx(r: u8, g: u8, b: u8) -> u8 {
    // 灰度
    if r == g && g == b {
        if r < 8 {
            return 16;
        }
        if r > 248 {
            return 231;
        }
        return ((r as u16 - 8) / 10 + 232) as u8;
    }

    // 6x6x6 色立方体
    let rc = (r as u16 * 5 / 255) as u8;
    let gc = (g as u16 * 5 / 255) as u8;
    let bc = (b as u16 * 5 / 255) as u8;
    16 + 36 * rc + 6 * gc + bc
}

/// 异步运行 TUI 应用（使用 tokio 通道）。
///
/// 返回值是事件接收通道，调用方需自行处理事件分发。
/// 适合集成到已有的 tokio runtime 中。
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

    /// 校验 RunConfig 默认值。
    #[test]
    fn run_config_default() {
        let config = RunConfig::default();
        assert_eq!(config.tick_rate, Duration::from_millis(50));
        assert!(config.clear_on_exit);
        assert!(!config.scrollback_mode);
    }

    /// 校验 scrollback 模式配置。
    #[test]
    fn run_config_scrollback_mode() {
        let config = RunConfig {
            scrollback_mode: true,
            ..Default::default()
        };
        assert!(config.scrollback_mode);
    }

    /// 校验 color_to_ansi256 基础颜色映射。
    #[test]
    fn color_to_ansi256_basic() {
        assert_eq!(color_to_ansi256(ratatui::style::Color::Black), 0);
        assert_eq!(color_to_ansi256(ratatui::style::Color::Red), 1);
        assert_eq!(color_to_ansi256(ratatui::style::Color::Green), 2);
        assert_eq!(color_to_ansi256(ratatui::style::Color::Reset), 0);
    }

    /// 校验 rgb_to_ansi256_approx 灰度映射。
    #[test]
    fn rgb_to_ansi256_gray() {
        let gray = rgb_to_ansi256_approx(128, 128, 128);
        assert!((232..=255).contains(&gray));
    }

    /// 校验 spawn_event_reader 返回通道。
    #[test]
    fn spawn_event_reader_returns_channel() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let rx = rt.block_on(async { spawn_event_reader() });
        assert!(rx.capacity() > 0);
    }

    /// 校验 render_message_for_scrollback 用户消息。
    #[test]
    fn render_user_message() {
        let theme = crate::views::theme::Theme::default();
        let msg = crate::messages_v2::MessageItemV2::new(
            crate::messages_v2::MessageRoleV2::User,
            crate::messages_v2::MessageBlockV2::Markdown("hello".to_string()),
        );
        let rendered = render_message_for_scrollback(&msg, &theme);
        assert!(rendered.contains("hello"));
        assert!(rendered.contains(">"));
    }

    /// 校验 render_message_for_scrollback 工具消息。
    #[test]
    fn render_tool_message() {
        let theme = crate::views::theme::Theme::default();
        let msg = crate::messages_v2::MessageItemV2::new(
            crate::messages_v2::MessageRoleV2::Tool,
            crate::messages_v2::MessageBlockV2::ToolUse {
                name: "Bash".to_string(),
                input_summary: None,
                status: crate::messages_v2::ToolStatus::Running,
            },
        );
        let rendered = render_message_for_scrollback(&msg, &theme);
        assert!(rendered.contains("Bash"));
        assert!(rendered.contains("Running"));
    }
}
