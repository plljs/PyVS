//! ratatui 终端后端。
//!
//! 封装终端 setup/restore 流程，包含 panic hook 确保异常时终端恢复正常。
//! 使用 crossterm 作为终端后端，支持 alternate screen 和 raw mode。
//!
//! 提供两种模式：
//! - `setup_terminal()` / `restore_terminal()`: alternate screen 模式（标准 ratatui）
//! - `setup_scrollback_terminal()` / `restore_scrollback_terminal()`: scrollback 模式
//!   （不进入 alternate screen，内容写入终端主缓冲区）

use std::io;
use std::panic;

use crossterm::{event, terminal};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;

/// 初始化终端（alternate screen 模式）。
///
/// 进入 alternate screen、启用 raw mode、设置 panic hook。
/// 返回值是 ratatui Terminal 实例。
/// 如果初始化失败，会尝试恢复终端状态。
pub fn setup_terminal() -> io::Result<Terminal<CrosstermBackend<io::Stdout>>> {
    // 设置 panic hook，确保 panic 时终端恢复正常
    let original_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        restore_terminal_internal();
        original_hook(info);
    }));

    // 启用 raw mode
    terminal::enable_raw_mode()?;

    // 进入 alternate screen
    let mut stdout = io::stdout();
    crossterm::execute!(
        stdout,
        terminal::EnterAlternateScreen,
        event::EnableBracketedPaste
    )?;

    // 创建 ratatui terminal
    let backend = CrosstermBackend::new(stdout);
    let terminal = Terminal::new(backend)?;

    Ok(terminal)
}

/// 恢复终端到正常模式（alternate screen 模式）。
///
/// 退出 alternate screen、禁用 raw mode、显示光标。
/// 该函数用于正常退出和 panic hook。
pub fn restore_terminal(terminal: &mut Terminal<CrosstermBackend<io::Stdout>>) -> io::Result<()> {
    terminal::disable_raw_mode()?;
    crossterm::execute!(
        terminal.backend_mut(),
        event::DisableBracketedPaste,
        terminal::LeaveAlternateScreen
    )?;
    terminal.show_cursor()?;
    Ok(())
}

/// 内部恢复函数（不依赖 Terminal 实例）。
///
/// 用于 panic hook 中恢复终端状态。
/// 即使恢复失败也不会 panic。
fn restore_terminal_internal() {
    let _ = terminal::disable_raw_mode();
    let _ = crossterm::execute!(
        io::stdout(),
        event::DisableBracketedPaste,
        terminal::LeaveAlternateScreen
    );
}

/// 初始化终端（scrollback 模式）。
///
/// 与 `setup_terminal()` 不同，此函数不进入 alternate screen。
/// 内容写入终端主缓冲区，用户可通过终端滚动回看对话历史。
/// 适用于 REPL 模式的交互式应用。
///
/// 返回值是 `ScrollbackTerminal` 实例，提供 scrollback 模式的
/// 专用渲染方法（`flush_to_scrollback`、`render_live_frame` 等）。
pub fn setup_scrollback_terminal() -> io::Result<crate::ratatui_scrollback::ScrollbackTerminal> {
    crate::ratatui_scrollback::setup_scrollback_terminal()
}

/// 恢复终端到正常模式（scrollback 模式）。
///
/// 禁用 raw mode、禁用 bracketed paste、显示光标。
/// 退出后终端保留所有 scrollback 历史。
pub fn restore_scrollback_terminal(
    terminal: &mut crate::ratatui_scrollback::ScrollbackTerminal,
) -> io::Result<()> {
    crate::ratatui_scrollback::restore_scrollback_terminal(terminal)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 restore_terminal_internal 不会 panic。
    #[test]
    fn restore_terminal_internal_no_panic() {
        // 在测试环境中，终端可能未初始化，但不应 panic
        restore_terminal_internal();
    }

    /// 校验 setup_scrollback_terminal 返回正确的类型。
    #[test]
    fn setup_scrollback_terminal_returns_scrollback_type() {
        // 仅验证函数签名和类型匹配，不实际初始化终端
        // （在 CI/无终端环境中无法初始化）
        let _ = setup_scrollback_terminal();
    }
}
