//! Theme module for ratatui rendering.
//!
//! Maps existing `Color`/`TextStyle` to ratatui `Style`/`Color`,
//! and provides semantic styles for UI components.

use ratatui::style::{Color as RatatuiColor, Modifier, Style};
use ratatui::widgets::{Block, BorderType, Borders};

use crate::core::Color;

/// Map the crate's `Color` enum to ratatui `Color`.
pub fn to_ratatui_color(color: Color) -> RatatuiColor {
    match color {
        Color::Text => RatatuiColor::Reset,
        Color::Dim => RatatuiColor::DarkGray,
        Color::Suggestion => RatatuiColor::Cyan,
        Color::Warning => RatatuiColor::Yellow,
        Color::Error => RatatuiColor::Red,
        Color::Success => RatatuiColor::Green,
        Color::InverseText => RatatuiColor::Black,
        Color::Rgb(r, g, b) => RatatuiColor::Rgb(r, g, b),
        Color::Hex(r, g, b) => RatatuiColor::Rgb(r, g, b),
        Color::Ansi256(n) => RatatuiColor::Indexed(n),
        Color::AnsiBlack => RatatuiColor::Black,
        Color::AnsiRed => RatatuiColor::Red,
        Color::AnsiGreen => RatatuiColor::Green,
        Color::AnsiYellow => RatatuiColor::Yellow,
        Color::AnsiBlue => RatatuiColor::Blue,
        Color::AnsiMagenta => RatatuiColor::Magenta,
        Color::AnsiCyan => RatatuiColor::Cyan,
        Color::AnsiWhite => RatatuiColor::White,
        Color::AnsiBlackBright => RatatuiColor::DarkGray,
        Color::AnsiRedBright => RatatuiColor::LightRed,
        Color::AnsiGreenBright => RatatuiColor::LightGreen,
        Color::AnsiYellowBright => RatatuiColor::LightYellow,
        Color::AnsiBlueBright => RatatuiColor::LightBlue,
        Color::AnsiMagentaBright => RatatuiColor::LightMagenta,
        Color::AnsiCyanBright => RatatuiColor::LightCyan,
        Color::AnsiWhiteBright => RatatuiColor::Gray,
    }
}

/// Convert the crate's `TextStyle` to ratatui `Style`.
pub fn to_ratatui_style(ts: &crate::core::TextStyle) -> Style {
    let mut style = Style::default();
    if let Some(fg) = ts.color {
        style = style.fg(to_ratatui_color(fg));
    }
    if let Some(bg) = ts.background {
        style = style.bg(to_ratatui_color(bg));
    }
    let mut mods = Modifier::empty();
    if ts.bold {
        mods |= Modifier::BOLD;
    }
    if ts.dim {
        mods |= Modifier::DIM;
    }
    if ts.italic {
        mods |= Modifier::ITALIC;
    }
    if ts.underline {
        mods |= Modifier::UNDERLINED;
    }
    if ts.strikethrough {
        mods |= Modifier::CROSSED_OUT;
    }
    if ts.inverse {
        mods |= Modifier::REVERSED;
    }
    if !mods.is_empty() {
        style = style.add_modifier(mods);
    }
    style
}

/// Semantic theme for the TUI.
#[derive(Debug, Clone)]
pub struct Theme {
    /// User message style.
    pub user_msg: Style,
    /// Assistant message style.
    pub assistant_msg: Style,
    /// System message style.
    pub system_msg: Style,
    /// Tool message style.
    pub tool_msg: Style,
    /// Thinking message style.
    pub thinking_msg: Style,
    /// Error message style.
    pub error_msg: Style,
    /// Code block background.
    pub code_bg: Style,
    /// Inline code style.
    pub inline_code: Style,
    /// Heading style (H1).
    pub heading1: Style,
    /// Heading style (H2).
    pub heading2: Style,
    /// Heading style (H3+).
    pub heading3: Style,
    /// Bold text.
    pub bold: Style,
    /// Italic text.
    pub italic: Style,
    /// Link style.
    pub link: Style,
    /// Dim/muted text.
    pub dim: Style,
    /// Input prompt style.
    pub prompt: Style,
    /// Status bar background.
    pub status_bar: Style,
    /// Selection highlight.
    pub selection: Style,
    /// Vim mode indicator.
    pub vim_normal: Style,
    /// Vim insert mode.
    pub vim_insert: Style,
    /// Vim command mode.
    pub vim_command: Style,
    /// Border style.
    pub border: Style,
    /// Active border (focused widget).
    pub border_active: Style,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            user_msg: Style::default().fg(RatatuiColor::Cyan),
            assistant_msg: Style::default().fg(RatatuiColor::White),
            system_msg: Style::default().fg(RatatuiColor::DarkGray),
            tool_msg: Style::default().fg(RatatuiColor::Yellow),
            thinking_msg: Style::default().fg(RatatuiColor::DarkGray),
            error_msg: Style::default().fg(RatatuiColor::Red),
            code_bg: Style::default().bg(RatatuiColor::Rgb(40, 44, 52)),
            inline_code: Style::default()
                .fg(RatatuiColor::Cyan)
                .bg(RatatuiColor::DarkGray),
            heading1: Style::default()
                .fg(RatatuiColor::LightCyan)
                .add_modifier(Modifier::BOLD),
            heading2: Style::default()
                .fg(RatatuiColor::Cyan)
                .add_modifier(Modifier::BOLD),
            heading3: Style::default()
                .fg(RatatuiColor::Blue)
                .add_modifier(Modifier::BOLD),
            bold: Style::default().add_modifier(Modifier::BOLD),
            italic: Style::default().add_modifier(Modifier::ITALIC),
            link: Style::default()
                .fg(RatatuiColor::Blue)
                .add_modifier(Modifier::UNDERLINED),
            dim: Style::default().fg(RatatuiColor::DarkGray),
            prompt: Style::default().fg(RatatuiColor::Cyan),
            status_bar: Style::default()
                .fg(RatatuiColor::White)
                .bg(RatatuiColor::DarkGray),
            selection: Style::default().bg(RatatuiColor::DarkGray),
            vim_normal: Style::default()
                .fg(RatatuiColor::Black)
                .bg(RatatuiColor::Green),
            vim_insert: Style::default()
                .fg(RatatuiColor::Black)
                .bg(RatatuiColor::Blue),
            vim_command: Style::default()
                .fg(RatatuiColor::Black)
                .bg(RatatuiColor::Yellow),
            border: Style::default().fg(RatatuiColor::DarkGray),
            border_active: Style::default().fg(RatatuiColor::Cyan),
        }
    }
}

impl Theme {
    /// Create a default block with border for a widget area.
    pub fn block<'a>(&self, title: &'a str) -> Block<'a> {
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(self.border)
            .title(title)
    }

    /// Create an active (focused) block.
    pub fn block_active<'a>(&self, title: &'a str) -> Block<'a> {
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(self.border_active)
            .title(title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_color_mapping() {
        assert_eq!(to_ratatui_color(Color::Error), RatatuiColor::Red);
        assert_eq!(to_ratatui_color(Color::Success), RatatuiColor::Green);
        assert_eq!(to_ratatui_color(Color::Warning), RatatuiColor::Yellow);
        assert_eq!(to_ratatui_color(Color::Suggestion), RatatuiColor::Cyan);
        assert_eq!(to_ratatui_color(Color::Dim), RatatuiColor::DarkGray);
        assert_eq!(
            to_ratatui_color(Color::Rgb(255, 128, 0)),
            RatatuiColor::Rgb(255, 128, 0)
        );
        assert_eq!(
            to_ratatui_color(Color::Ansi256(42)),
            RatatuiColor::Indexed(42)
        );
    }

    #[test]
    fn theme_style_generation() {
        let theme = Theme::default();
        // 用户消息应为青色
        assert_eq!(theme.user_msg.fg, Some(RatatuiColor::Cyan));
        // 错误应为红色
        assert_eq!(theme.error_msg.fg, Some(RatatuiColor::Red));
        // Bold should have BOLD modifier
        assert!(theme.bold.add_modifier.contains(Modifier::BOLD));
        // Italic should have ITALIC modifier
        assert!(theme.italic.add_modifier.contains(Modifier::ITALIC));
    }

    #[test]
    fn text_style_to_ratatui_conversion() {
        let ts = crate::core::TextStyle {
            bold: true,
            color: Some(Color::Error),
            background: Some(Color::AnsiBlue),
            ..Default::default()
        };
        let style = to_ratatui_style(&ts);
        assert_eq!(style.fg, Some(RatatuiColor::Red));
        assert_eq!(style.bg, Some(RatatuiColor::Blue));
        assert!(style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn theme_block_has_border() {
        let theme = Theme::default();
        let block = theme.block("Test");
        // Block 应带有边框创建 — 通过渲染验证
        let area = ratatui::layout::Rect::new(0, 0, 20, 3);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        ratatui::widgets::Widget::render(block, area, &mut buf);
        // 边框字符应该存在
        let content = buf.content();
        let has_border = content
            .iter()
            .any(|c| c.symbol() == "│" || c.symbol() == "─");
        assert!(has_border, "Expected border characters in rendered block");
    }
}
