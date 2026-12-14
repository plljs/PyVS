//! 终端后端。
//!
//! 使用 crossterm 实现终端 raw mode、备用屏幕、大小检测和事件读取。

use crate::core::TuiError;
use crate::cursor::CursorState;
use crate::mouse::{MouseButton, MouseEvent, MouseEventKind};
use crate::terminal::{TerminalEvent, TerminalFocusState};
use crossterm::{
    cursor as crossterm_cursor,
    event::{
        self, DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
        Event, KeyEventKind as CrosstermKeyEventKind, KeyModifiers as CrosstermKeyModifiers,
        MouseButton as CrosstermMouseButton, MouseEventKind as CrosstermMouseEventKind,
    },
    execute,
    terminal::{self, Clear, ClearType},
};
use std::io::{Stdout, Write, stdout};
use std::time::Duration;

/// 旧 TS `ENABLE_KITTY_KEYBOARD`：CSI > 1 u。
///
/// 这会 push Kitty keyboard protocol flags=1，用于区分 Shift+Enter、
/// Ctrl+Shift+letter 等扩展按键。不要用 crossterm 的 Pop 命令配对，
/// crossterm 0.28 写出 `CSI <1u`，旧实现清理序列是 `CSI <u`。
pub(crate) const ENABLE_KITTY_KEYBOARD: &str = "\x1b[>1u";
/// 旧 TS `DISABLE_KITTY_KEYBOARD`：CSI < u。
pub(crate) const DISABLE_KITTY_KEYBOARD: &str = "\x1b[<u";
/// 旧 TS `ENABLE_MODIFY_OTHER_KEYS`：CSI > 4 ; 2 m。
pub(crate) const ENABLE_MODIFY_OTHER_KEYS: &str = "\x1b[>4;2m";
/// 旧 TS `DISABLE_MODIFY_OTHER_KEYS`：CSI > 4 m。
pub(crate) const DISABLE_MODIFY_OTHER_KEYS: &str = "\x1b[>4m";
/// 旧 TS `ENABLE_MOUSE_TRACKING`：1000 + 1002 + 1003 + 1006。
pub(crate) const ENABLE_MOUSE_TRACKING: &str = "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h";
/// 旧 TS `DISABLE_MOUSE_TRACKING`：1006 + 1003 + 1002 + 1000。
pub(crate) const DISABLE_MOUSE_TRACKING: &str = "\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l";
/// 旧 TS `ENTER_ALT_SCREEN`：DECSET 1049。
pub(crate) const ENTER_ALT_SCREEN: &str = "\x1b[?1049h";
/// 关闭终端自动换行 (DECAWM, DECRST 7)。全屏 diff 渲染逐格绝对定位写入，
/// autowrap 开启时往最后一列写字符会触发终端自动换行/滚动，污染下一行且
/// 无法被下一帧 diff 清除——这是滚动残影“无法消除”的根因。
pub(crate) const DISABLE_AUTOWRAP: &str = "\x1b[?7l";
/// 恢复终端自动换行 (DECSET 7)，退出 TUI 时还原终端默认行为。
pub(crate) const ENABLE_AUTOWRAP: &str = "\x1b[?7h";
/// 开始同步更新 (DEC mode 2026)。终端在收到 END_SYNC 前缓冲本帧全部写入，
/// 一次性原子刷新，消除滚动时逐格写入造成的撕裂/频闪。未支持该模式的终端
/// 会静默忽略，不影响正确性。
pub const BEGIN_SYNC_UPDATE: &str = "\x1b[?2026h";
/// 结束同步更新 (DEC mode 2026)，触发本帧原子刷新。
pub const END_SYNC_UPDATE: &str = "\x1b[?2026l";
/// 旧 TS `ERASE_SCREEN`：CSI 2 J。
pub(crate) const ERASE_SCREEN: &str = "\x1b[2J";
/// 旧 TS `CURSOR_HOME`：CSI H。
pub(crate) const CURSOR_HOME: &str = "\x1b[H";
/// 非破坏性的 stdin-resume mode reassert gap，与旧 `STDIN_RESUME_GAP_MS` 一致。
pub const STDIN_RESUME_GAP: Duration = Duration::from_secs(5);

/// 终端后端。
///
/// 管理终端 raw mode、备用屏幕、光标和输出。
pub struct TerminalBackend {
    stdout: Stdout,
    cursor: CursorState,
    raw_mode: bool,
    alt_screen: bool,
    mouse_enabled: bool,
    bracketed_paste_enabled: bool,
    focus_reporting_enabled: bool,
    extended_keys_enabled: bool,
}

impl Default for TerminalBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalBackend {
    /// 创建终端后端（不进入 raw mode）。
    pub fn new() -> Self {
        Self {
            stdout: stdout(),
            cursor: CursorState::new(),
            raw_mode: false,
            alt_screen: false,
            mouse_enabled: false,
            bracketed_paste_enabled: false,
            focus_reporting_enabled: false,
            extended_keys_enabled: false,
        }
    }

    /// 获取终端大小。
    pub fn size(&self) -> Result<(u16, u16), TuiError> {
        terminal::size().map_err(|e| TuiError::IoError {
            reason: e.to_string(),
        })
    }

    /// 进入 raw mode。
    pub fn enter_raw_mode(&mut self) -> Result<(), TuiError> {
        if !self.raw_mode {
            terminal::enable_raw_mode().map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            self.raw_mode = true;
        }
        Ok(())
    }

    /// 退出 raw mode。
    pub fn exit_raw_mode(&mut self) -> Result<(), TuiError> {
        if self.raw_mode {
            terminal::disable_raw_mode().map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            self.raw_mode = false;
        }
        Ok(())
    }

    /// 进入备用屏幕。
    pub fn enter_alt_screen(&mut self) -> Result<(), TuiError> {
        if !self.alt_screen {
            self.write_str(ENTER_ALT_SCREEN)?;
            // 进入备用屏幕后立即关闭自动换行，避免逐格写入最后一列触发换行残影。
            self.write_str(DISABLE_AUTOWRAP)?;
            self.alt_screen = true;
        }
        Ok(())
    }

    /// 强制重进备用屏幕、清屏、光标归位，并按当前状态重启鼠标追踪。
    ///
    /// 这对应旧 `Ink.reenterAltScreen()`。它故意不检查 `self.alt_screen`，
    /// 因为旧路径用于自愈终端侧丢失 1049 模式、但应用状态仍认为在
    /// alt-screen 的情况。调用方必须只在有强信号时使用；普通 stdin
    /// resume gap 仍应走非破坏性的 `reassert_terminal_modes()`。
    pub fn reenter_alt_screen(&mut self) -> Result<(), TuiError> {
        self.write_str(&alt_screen_reentry_sequence(self.mouse_enabled))?;
        self.alt_screen = true;
        Ok(())
    }

    /// 退出备用屏幕。
    pub fn exit_alt_screen(&mut self) -> Result<(), TuiError> {
        if self.alt_screen {
            // 还原自动换行，避免退出后主屏幕继承 DECAWM 关闭状态。
            self.write_str(ENABLE_AUTOWRAP)?;
            execute!(self.stdout, terminal::LeaveAlternateScreen).map_err(|e| {
                TuiError::IoError {
                    reason: e.to_string(),
                }
            })?;
            self.alt_screen = false;
        }
        Ok(())
    }

    /// 启用鼠标事件。
    pub fn enable_mouse(&mut self) -> Result<(), TuiError> {
        if !self.mouse_enabled {
            // Windows reads native INPUT_RECORD events; VT tracking alone does not
            // enable ENABLE_MOUSE_INPUT or disable Quick Edit selection interception.
            #[cfg(windows)]
            execute!(self.stdout, event::EnableMouseCapture).map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            self.write_str(ENABLE_MOUSE_TRACKING)?;
            self.mouse_enabled = true;
        }
        Ok(())
    }

    /// 禁用鼠标事件。
    pub fn disable_mouse(&mut self) -> Result<(), TuiError> {
        if self.mouse_enabled {
            self.write_str(DISABLE_MOUSE_TRACKING)?;
            #[cfg(windows)]
            execute!(self.stdout, event::DisableMouseCapture).map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            self.mouse_enabled = false;
        }
        Ok(())
    }

    /// 启用 bracketed paste，让终端粘贴以单个 Paste 事件进入。
    pub fn enable_bracketed_paste(&mut self) -> Result<(), TuiError> {
        if !self.bracketed_paste_enabled {
            execute!(self.stdout, EnableBracketedPaste).map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            self.bracketed_paste_enabled = true;
        }
        Ok(())
    }

    /// 禁用 bracketed paste。
    pub fn disable_bracketed_paste(&mut self) -> Result<(), TuiError> {
        if self.bracketed_paste_enabled {
            execute!(self.stdout, DisableBracketedPaste).map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            self.bracketed_paste_enabled = false;
        }
        Ok(())
    }

    /// 启用终端焦点变化上报。
    pub fn enable_focus_reporting(&mut self) -> Result<(), TuiError> {
        if !self.focus_reporting_enabled {
            execute!(self.stdout, EnableFocusChange).map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            self.focus_reporting_enabled = true;
        }
        Ok(())
    }

    /// 禁用终端焦点变化上报。
    pub fn disable_focus_reporting(&mut self) -> Result<(), TuiError> {
        if self.focus_reporting_enabled {
            execute!(self.stdout, DisableFocusChange).map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            self.focus_reporting_enabled = false;
        }
        Ok(())
    }

    /// 启用扩展键盘上报。
    ///
    /// 对齐旧 `App.tsx` raw-mode 入口：先 push Kitty keyboard protocol，
    /// 再启用 xterm modifyOtherKeys level 2。tmux 通常接受后者并可转发为
    /// CSI-u 形态。
    pub fn enable_extended_keys(&mut self) -> Result<(), TuiError> {
        if !self.extended_keys_enabled {
            self.write_str(ENABLE_KITTY_KEYBOARD)?;
            self.write_str(ENABLE_MODIFY_OTHER_KEYS)?;
            self.extended_keys_enabled = true;
        }
        Ok(())
    }

    /// 重申 stdin 长时间静默后可能丢失的终端私有模式。
    ///
    /// 对齐旧 `Ink.reassertTerminalModes(false)`：扩展键使用
    /// pop-before-push 防止 Kitty keyboard stack 累积；mouse tracking
    /// 仅在当前配置启用时重写 DECSET。这个路径不重进 alt-screen、不清屏，
    /// 也不重写 bracketed paste/focus reporting。
    pub fn reassert_terminal_modes(&mut self) -> Result<(), TuiError> {
        self.write_str(&terminal_mode_reassert_sequence(
            self.extended_keys_enabled,
            self.mouse_enabled,
        ))?;
        Ok(())
    }

    /// 禁用扩展键盘上报。
    ///
    /// 对齐旧 `App.tsx` raw-mode 退出顺序：先 reset modifyOtherKeys，
    /// 再 pop Kitty keyboard protocol。
    pub fn disable_extended_keys(&mut self) -> Result<(), TuiError> {
        if self.extended_keys_enabled {
            self.write_str(DISABLE_MODIFY_OTHER_KEYS)?;
            self.write_str(DISABLE_KITTY_KEYBOARD)?;
            self.extended_keys_enabled = false;
        }
        Ok(())
    }

    /// 清屏。
    pub fn clear(&mut self) -> Result<(), TuiError> {
        execute!(self.stdout, Clear(ClearType::All)).map_err(|e| TuiError::IoError {
            reason: e.to_string(),
        })
    }

    /// 写入原始字节。
    pub fn write(&mut self, data: &[u8]) -> Result<(), TuiError> {
        self.stdout.write_all(data).map_err(|e| TuiError::IoError {
            reason: e.to_string(),
        })
    }

    /// 写入字符串。
    pub fn write_str(&mut self, data: &str) -> Result<(), TuiError> {
        self.write(data.as_bytes())
    }

    /// 刷新输出缓冲区。
    pub fn flush(&mut self) -> Result<(), TuiError> {
        self.stdout.flush().map_err(|e| TuiError::IoError {
            reason: e.to_string(),
        })
    }

    /// 隐藏光标。
    pub fn hide_cursor(&mut self) -> Result<(), TuiError> {
        execute!(self.stdout, crossterm_cursor::Hide).map_err(|e| TuiError::IoError {
            reason: e.to_string(),
        })?;
        self.cursor.set_visible(false);
        Ok(())
    }

    /// 显示光标。
    pub fn show_cursor(&mut self) -> Result<(), TuiError> {
        execute!(self.stdout, crossterm_cursor::Show).map_err(|e| TuiError::IoError {
            reason: e.to_string(),
        })?;
        self.cursor.set_visible(true);
        Ok(())
    }

    /// 移动光标到指定位置。
    pub fn move_cursor_to(&mut self, x: u16, y: u16) -> Result<(), TuiError> {
        execute!(self.stdout, crossterm_cursor::MoveTo(x, y)).map_err(|e| TuiError::IoError {
            reason: e.to_string(),
        })?;
        self.cursor.set_position(x as usize, y as usize);
        Ok(())
    }

    /// 读取一个事件（非阻塞或带超时）。
    pub fn poll_event(&self, timeout: Duration) -> Result<Option<TerminalEvent>, TuiError> {
        while event::poll(timeout).map_err(|e| TuiError::IoError {
            reason: e.to_string(),
        })? {
            let evt = event::read().map_err(|e| TuiError::IoError {
                reason: e.to_string(),
            })?;
            if let Some(event) = map_event(evt) {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }
}

impl Drop for TerminalBackend {
    fn drop(&mut self) {
        let _ = self.disable_extended_keys();
        let _ = self.disable_mouse();
        let _ = self.disable_bracketed_paste();
        let _ = self.disable_focus_reporting();
        // 兜底还原自动换行：若 exit_alt_screen 已运行则为幂等无害写入，
        // 若应用异常退出未走正常路径，这里保证终端不残留 DECAWM 关闭状态。
        let _ = self.write_str(ENABLE_AUTOWRAP);
        let _ = self.exit_alt_screen();
        let _ = self.exit_raw_mode();
        let _ = self.show_cursor();
    }
}

fn map_event(evt: Event) -> Option<TerminalEvent> {
    match evt {
        Event::Key(key) => match key.kind {
            CrosstermKeyEventKind::Press | CrosstermKeyEventKind::Repeat => Some(
                TerminalEvent::Key(crate::input::crossterm_key_to_key_event(key)),
            ),
            CrosstermKeyEventKind::Release => None,
        },
        Event::Mouse(mouse) => {
            let kind = match mouse.kind {
                CrosstermMouseEventKind::Down(btn) => MouseEventKind::Press(map_mouse_btn(btn)),
                CrosstermMouseEventKind::Up(btn) => MouseEventKind::Release(map_mouse_btn(btn)),
                CrosstermMouseEventKind::Drag(btn) => MouseEventKind::Drag(map_mouse_btn(btn)),
                CrosstermMouseEventKind::Moved => MouseEventKind::Move,
                CrosstermMouseEventKind::ScrollUp => MouseEventKind::ScrollUp,
                CrosstermMouseEventKind::ScrollDown => MouseEventKind::ScrollDown,
                CrosstermMouseEventKind::ScrollLeft => MouseEventKind::ScrollLeft,
                CrosstermMouseEventKind::ScrollRight => MouseEventKind::ScrollRight,
            };
            Some(TerminalEvent::Mouse(MouseEvent {
                kind,
                x: mouse.column as usize,
                y: mouse.row as usize,
                modifiers: crate::input::KeyModifiers {
                    ctrl: mouse.modifiers.contains(CrosstermKeyModifiers::CONTROL),
                    alt: mouse.modifiers.contains(CrosstermKeyModifiers::ALT),
                    shift: mouse.modifiers.contains(CrosstermKeyModifiers::SHIFT),
                },
            }))
        }
        Event::Resize(w, h) => Some(TerminalEvent::Resize(
            crate::core::Viewport::new(w as usize, h as usize).unwrap_or(crate::core::Viewport {
                width: 80,
                height: 24,
            }),
        )),
        Event::Paste(text) => Some(TerminalEvent::ClipboardPaste(text)),
        Event::FocusGained => Some(TerminalEvent::FocusChanged(TerminalFocusState::Focused)),
        Event::FocusLost => Some(TerminalEvent::FocusChanged(TerminalFocusState::Blurred)),
    }
}

fn map_mouse_btn(btn: CrosstermMouseButton) -> MouseButton {
    match btn {
        CrosstermMouseButton::Left => MouseButton::Left,
        CrosstermMouseButton::Right => MouseButton::Right,
        CrosstermMouseButton::Middle => MouseButton::Middle,
    }
}

fn terminal_mode_reassert_sequence(extended_keys_enabled: bool, mouse_enabled: bool) -> String {
    let mut sequence = String::new();
    if extended_keys_enabled {
        sequence.push_str(DISABLE_KITTY_KEYBOARD);
        sequence.push_str(ENABLE_KITTY_KEYBOARD);
        sequence.push_str(ENABLE_MODIFY_OTHER_KEYS);
    }
    if mouse_enabled {
        sequence.push_str(ENABLE_MOUSE_TRACKING);
    }
    // 长时间静默后终端可能恢复默认自动换行，重申关闭以维持 diff 渲染不溢出。
    sequence.push_str(DISABLE_AUTOWRAP);
    sequence
}

fn alt_screen_reentry_sequence(mouse_enabled: bool) -> String {
    let mut sequence = String::new();
    sequence.push_str(ENTER_ALT_SCREEN);
    // 重进 alt-screen 时终端可能已恢复默认 autowrap，必须重新关闭。
    sequence.push_str(DISABLE_AUTOWRAP);
    sequence.push_str(ERASE_SCREEN);
    sequence.push_str(CURSOR_HOME);
    if mouse_enabled {
        sequence.push_str(ENABLE_MOUSE_TRACKING);
    }
    sequence
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_backend_creates() {
        let backend = TerminalBackend::new();
        assert!(!backend.raw_mode);
        assert!(!backend.alt_screen);
        assert!(!backend.mouse_enabled);
        assert!(!backend.bracketed_paste_enabled);
        assert!(!backend.focus_reporting_enabled);
        assert!(!backend.extended_keys_enabled);
    }

    #[test]
    fn terminal_backend_extended_key_sequences_match_legacy_app_raw_mode() {
        assert_eq!(ENABLE_KITTY_KEYBOARD, "\x1b[>1u");
        assert_eq!(ENABLE_MODIFY_OTHER_KEYS, "\x1b[>4;2m");
        assert_eq!(DISABLE_MODIFY_OTHER_KEYS, "\x1b[>4m");
        assert_eq!(DISABLE_KITTY_KEYBOARD, "\x1b[<u");
    }

    #[test]
    fn terminal_backend_mouse_sequences_match_legacy_without_rxvt_1015() {
        assert_eq!(
            ENABLE_MOUSE_TRACKING,
            "\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1006h"
        );
        assert_eq!(
            DISABLE_MOUSE_TRACKING,
            "\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l"
        );
        assert!(!ENABLE_MOUSE_TRACKING.contains("1015"));
        assert!(!DISABLE_MOUSE_TRACKING.contains("1015"));
    }

    #[test]
    fn terminal_backend_resume_gap_matches_legacy_five_seconds() {
        assert_eq!(STDIN_RESUME_GAP, Duration::from_secs(5));
    }

    #[test]
    fn terminal_backend_reassert_sequence_matches_legacy_non_destructive_path() {
        let sequence = terminal_mode_reassert_sequence(true, true);
        assert_eq!(
            sequence,
            concat!(
                "\x1b[<u",
                "\x1b[>1u",
                "\x1b[>4;2m",
                "\x1b[?1000h",
                "\x1b[?1002h",
                "\x1b[?1003h",
                "\x1b[?1006h",
                // 重申关闭自动换行，维持 diff 渲染不溢出。
                "\x1b[?7l",
            )
        );
        assert!(!sequence.contains("?1049h"));
        assert!(!sequence.contains("[2J"));
        assert!(!sequence.contains("?2004h"));
        assert!(!sequence.contains("?1004h"));
    }

    #[test]
    fn terminal_backend_alt_screen_reentry_sequence_matches_legacy_destructive_path() {
        assert_eq!(
            alt_screen_reentry_sequence(true),
            concat!(
                "\x1b[?1049h",
                // 重进 alt-screen 后立即关闭自动换行。
                "\x1b[?7l",
                "\x1b[2J",
                "\x1b[H",
                "\x1b[?1000h",
                "\x1b[?1002h",
                "\x1b[?1003h",
                "\x1b[?1006h",
            )
        );

        let without_mouse = alt_screen_reentry_sequence(false);
        assert_eq!(without_mouse, "\x1b[?1049h\x1b[?7l\x1b[2J\x1b[H");
        assert!(!without_mouse.contains("?1000h"));
        assert!(!without_mouse.contains("?1006h"));
    }

    #[test]
    fn terminal_backend_maps_crossterm_paste_event() {
        assert_eq!(
            map_event(Event::Paste("hello\nworld".to_string())),
            Some(TerminalEvent::ClipboardPaste("hello\nworld".to_string()))
        );
    }

    #[test]
    fn terminal_backend_maps_crossterm_focus_events() {
        assert_eq!(
            map_event(Event::FocusGained),
            Some(TerminalEvent::FocusChanged(TerminalFocusState::Focused))
        );
        assert_eq!(
            map_event(Event::FocusLost),
            Some(TerminalEvent::FocusChanged(TerminalFocusState::Blurred))
        );
    }

    #[test]
    fn terminal_backend_filters_key_release_events() {
        use crossterm::event::{
            KeyCode as CrosstermKeyCode, KeyEvent as CrosstermKeyEvent,
            KeyModifiers as CrosstermKeyModifiers,
        };

        let press = map_event(Event::Key(CrosstermKeyEvent::new(
            CrosstermKeyCode::Up,
            CrosstermKeyModifiers::NONE,
        )));
        let release = map_event(Event::Key(CrosstermKeyEvent::new_with_kind(
            CrosstermKeyCode::Up,
            CrosstermKeyModifiers::NONE,
            CrosstermKeyEventKind::Release,
        )));

        assert!(matches!(
            press,
            Some(TerminalEvent::Key(crate::KeyEvent {
                code: crate::KeyCode::Up,
                ..
            }))
        ));
        assert_eq!(release, None);
    }

    #[test]
    fn terminal_backend_keeps_key_repeat_events_for_held_arrows() {
        use crossterm::event::{
            KeyCode as CrosstermKeyCode, KeyEvent as CrosstermKeyEvent,
            KeyModifiers as CrosstermKeyModifiers,
        };

        let repeat = map_event(Event::Key(CrosstermKeyEvent::new_with_kind(
            CrosstermKeyCode::Down,
            CrosstermKeyModifiers::NONE,
            CrosstermKeyEventKind::Repeat,
        )));

        assert!(matches!(
            repeat,
            Some(TerminalEvent::Key(crate::KeyEvent {
                code: crate::KeyCode::Down,
                ..
            }))
        ));
    }

    #[test]
    fn terminal_backend_maps_horizontal_wheel_without_turning_it_into_motion() {
        use crossterm::event::{KeyModifiers, MouseEvent as CrosstermMouseEvent};

        let left = map_event(Event::Mouse(CrosstermMouseEvent {
            kind: CrosstermMouseEventKind::ScrollLeft,
            column: 3,
            row: 4,
            modifiers: KeyModifiers::NONE,
        }));
        let right = map_event(Event::Mouse(CrosstermMouseEvent {
            kind: CrosstermMouseEventKind::ScrollRight,
            column: 5,
            row: 6,
            modifiers: KeyModifiers::NONE,
        }));

        assert!(matches!(
            left,
            Some(TerminalEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollLeft,
                x: 3,
                y: 4,
                ..
            }))
        ));
        assert!(matches!(
            right,
            Some(TerminalEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollRight,
                x: 5,
                y: 6,
                ..
            }))
        ));
    }
}
