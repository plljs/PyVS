//! 终端事件和命令。
//!
//! 对齐 Ink 的终端事件系统，覆盖键盘、鼠标、resize、剪贴板和退出。

use crate::core::{TuiError, Viewport};
use crate::input::KeyEvent;
use crate::mouse::MouseEvent;
use poem_i18n::t;
use std::collections::BTreeMap;

/// 终端焦点状态。
///
/// 对齐旧 `terminal-focus-state.ts`：不支持 DECSET 1004 的终端保持 `Unknown`；
/// 消费方应把 `Unknown` 当作 focused 处理，避免错误节流或隐藏光标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalFocusState {
    /// 终端明确获得焦点。
    Focused,
    /// 终端明确失去焦点。
    Blurred,
    /// 尚未收到终端焦点上报，或终端不支持焦点事件。
    Unknown,
}

impl TerminalFocusState {
    /// 返回当前状态是否应视作有焦点。
    pub fn is_focused(self) -> bool {
        !matches!(self, Self::Blurred)
    }
}

/// 终端事件。
///
/// 事件覆盖键盘、鼠标、重绘、缩放和退出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEvent {
    /// 键盘按键。
    Key(KeyEvent),
    /// 输入文本（向后兼容）。
    Input(String),
    /// 鼠标事件。
    Mouse(MouseEvent),
    /// 请求重绘。
    Tick,
    /// 终端缩放。
    Resize(Viewport),
    /// 剪贴板事件（粘贴文本）。
    ClipboardPaste(String),
    /// 终端焦点状态变化。
    FocusChanged(TerminalFocusState),
    /// 退出。
    Quit,
}

/// 终端命令。
///
/// 命令是运行时对真实终端适配层的输出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalCommand {
    /// 绘制一帧。
    Draw(String),
    /// 清屏。
    Clear,
    /// 设置光标位置。
    MoveCursor(u16, u16),
    /// 隐藏光标。
    HideCursor,
    /// 显示光标。
    ShowCursor,
    /// 进入备用屏幕。
    EnterAltScreen,
    /// 退出备用屏幕。
    ExitAltScreen,
    /// 启用终端焦点变化上报（DECSET 1004）。
    EnableFocusReporting,
    /// 禁用终端焦点变化上报（DECRST 1004）。
    DisableFocusReporting,
    /// 退出 raw mode。
    Exit,
}

/// 终端帧。
///
/// 帧保存视口和文本内容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalFrame {
    /// 视口。
    pub viewport: Viewport,
    /// 文本内容。
    pub content: String,
}

impl TerminalFrame {
    /// 创建终端帧。
    pub fn new(viewport: Viewport, content: impl Into<String>) -> Result<Self, TuiError> {
        let content = content.into();
        if content.len() > viewport.width.saturating_mul(viewport.height).max(1) * 8 {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.terminalFrameContentTooLarge"),
            });
        }
        Ok(Self { viewport, content })
    }
}

/// 终端配置。
#[derive(Debug, Clone)]
pub struct TerminalConfig {
    /// 是否启用备用屏幕。
    pub alt_screen: bool,
    /// 是否启用鼠标事件。
    pub mouse_enabled: bool,
    /// 是否启用 Kitty keyboard / xterm modifyOtherKeys 扩展按键上报。
    pub extended_keys_enabled: bool,
    /// 是否隐藏光标。
    pub hide_cursor: bool,
    /// Tick 间隔（毫秒）。
    pub tick_interval_ms: u64,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            alt_screen: false,
            mouse_enabled: false,
            extended_keys_enabled: supports_extended_keys_from_env(),
            hide_cursor: true,
            tick_interval_ms: 16,
        }
    }
}

/// 返回当前终端是否应启用 Kitty keyboard / modifyOtherKeys 扩展按键。
///
/// 对齐旧 `supportsExtendedKeys()`：只在已知能正确处理扩展键的终端上启用，
/// 避免 VS Code/xterm.js 等终端在 SSH 或集成终端中泄漏未覆盖的 CSI-u 形态。
pub fn supports_extended_keys_from_env() -> bool {
    let env_values: BTreeMap<String, String> = std::env::vars().collect();
    supports_extended_keys_from_env_values(&env_values)
}

fn supports_extended_keys_from_env_values(env_values: &BTreeMap<String, String>) -> bool {
    detect_terminal_from_env_values(env_values)
        .as_deref()
        .is_some_and(supports_extended_keys_terminal)
}

fn supports_extended_keys_terminal(terminal: &str) -> bool {
    matches!(
        terminal,
        "iTerm.app" | "kitty" | "WezTerm" | "ghostty" | "tmux" | "windows-terminal"
    )
}

fn detect_terminal_from_env_values(env_values: &BTreeMap<String, String>) -> Option<String> {
    if env_values.contains_key("CURSOR_TRACE_ID") {
        return Some("cursor".to_string());
    }
    if env_values
        .get("VSCODE_GIT_ASKPASS_MAIN")
        .is_some_and(|value| value.contains("cursor"))
    {
        return Some("cursor".to_string());
    }
    if env_values
        .get("VSCODE_GIT_ASKPASS_MAIN")
        .is_some_and(|value| value.contains("windsurf"))
    {
        return Some("windsurf".to_string());
    }
    if env_values
        .get("VSCODE_GIT_ASKPASS_MAIN")
        .is_some_and(|value| value.contains("antigravity"))
    {
        return Some("antigravity".to_string());
    }

    if env_values
        .get("TERM")
        .is_some_and(|term| term == "xterm-ghostty")
    {
        return Some("ghostty".to_string());
    }
    if env_values
        .get("TERM")
        .is_some_and(|term| term.contains("kitty"))
    {
        return Some("kitty".to_string());
    }
    if let Some(term_program) = env_values.get("TERM_PROGRAM") {
        return Some(term_program.clone());
    }
    if env_values.contains_key("TMUX") {
        return Some("tmux".to_string());
    }
    if env_values.contains_key("STY") {
        return Some("screen".to_string());
    }
    if env_values.contains_key("KONSOLE_VERSION") {
        return Some("konsole".to_string());
    }
    if env_values.contains_key("GNOME_TERMINAL_SERVICE") {
        return Some("gnome-terminal".to_string());
    }
    if env_values.contains_key("XTERM_VERSION") {
        return Some("xterm".to_string());
    }
    if env_values.contains_key("VTE_VERSION") {
        return Some("vte-based".to_string());
    }
    if env_values.contains_key("TERMINATOR_UUID") {
        return Some("terminator".to_string());
    }
    if env_values.contains_key("KITTY_WINDOW_ID") {
        return Some("kitty".to_string());
    }
    if env_values.contains_key("ALACRITTY_LOG") {
        return Some("alacritty".to_string());
    }
    if env_values.contains_key("TILIX_ID") {
        return Some("tilix".to_string());
    }
    if env_values.contains_key("WT_SESSION") {
        return Some("windows-terminal".to_string());
    }
    if env_values
        .get("SESSIONNAME")
        .is_some_and(|_| env_values.get("TERM").is_some_and(|term| term == "cygwin"))
    {
        return Some("cygwin".to_string());
    }
    if let Some(msystem) = env_values.get("MSYSTEM") {
        return Some(msystem.to_ascii_lowercase());
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(values: &[(&str, &str)]) -> BTreeMap<String, String> {
        values
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    #[test]
    fn terminal_frame_creation() {
        let viewport = Viewport::new(80, 24).unwrap();
        let frame = TerminalFrame::new(viewport, "Hello");
        assert!(frame.is_ok());
    }

    #[test]
    fn terminal_config_default() {
        let config = TerminalConfig::default();
        assert!(!config.alt_screen);
        assert!(!config.mouse_enabled);
        assert_eq!(
            config.extended_keys_enabled,
            supports_extended_keys_from_env()
        );
        assert!(config.hide_cursor);
    }

    #[test]
    fn extended_keys_allowlist_matches_legacy_supports_extended_keys() {
        for terminal in [
            "iTerm.app",
            "kitty",
            "WezTerm",
            "ghostty",
            "tmux",
            "windows-terminal",
        ] {
            assert!(supports_extended_keys_terminal(terminal), "{terminal}");
        }

        for terminal in [
            "vscode",
            "cursor",
            "xterm",
            "konsole",
            "screen",
            "alacritty",
        ] {
            assert!(!supports_extended_keys_terminal(terminal), "{terminal}");
        }
    }

    #[test]
    fn extended_keys_terminal_detection_matches_legacy_precedence() {
        assert!(supports_extended_keys_from_env_values(&env(&[(
            "TERM",
            "xterm-ghostty",
        )])));
        assert!(supports_extended_keys_from_env_values(&env(&[(
            "TERM",
            "xterm-kitty",
        )])));
        assert!(supports_extended_keys_from_env_values(&env(&[(
            "TERM_PROGRAM",
            "WezTerm",
        )])));
        assert!(supports_extended_keys_from_env_values(&env(&[(
            "TMUX",
            "/tmp/tmux-1000/default,1",
        )])));
        assert!(supports_extended_keys_from_env_values(&env(&[(
            "KITTY_WINDOW_ID",
            "1",
        )])));
        assert!(supports_extended_keys_from_env_values(&env(&[(
            "WT_SESSION",
            "session",
        )])));

        assert!(!supports_extended_keys_from_env_values(&env(&[(
            "TERM_PROGRAM",
            "vscode",
        )])));
        assert!(!supports_extended_keys_from_env_values(&env(&[(
            "XTERM_VERSION",
            "XTerm(390)",
        )])));
        assert_eq!(
            detect_terminal_from_env_values(&env(&[
                ("TERM", "xterm-kitty"),
                ("TERM_PROGRAM", "vscode")
            ]))
            .as_deref(),
            Some("kitty")
        );
    }

    #[test]
    fn terminal_focus_state_unknown_counts_as_focused_like_legacy() {
        assert!(TerminalFocusState::Unknown.is_focused());
        assert!(TerminalFocusState::Focused.is_focused());
        assert!(!TerminalFocusState::Blurred.is_focused());
    }
}
