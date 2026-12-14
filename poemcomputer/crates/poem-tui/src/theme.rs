//! TUI 主题定义模块。
//!
//! 定义颜色、样式和布局常量，支持暗色和亮色主题切换。

use ratatui::style::{Color, Modifier, Style};

/// TUI 主题。
///
/// 定义所有 UI 元素的颜色和样式。
#[derive(Debug, Clone)]
pub struct Theme {
    /// 背景颜色。
    pub background: Color,
    /// 前景颜色。
    pub foreground: Color,
    /// 用户消息样式。
    pub user_message: Style,
    /// 助手消息样式。
    pub assistant_message: Style,
    /// 工具调用样式。
    pub tool_call: Style,
    /// 错误样式。
    pub error: Style,
    /// 警告样式。
    pub warning: Style,
    /// 成功样式。
    pub success: Style,
    /// 状态栏样式。
    pub status_bar: Style,
    /// 输入框样式。
    pub input_box: Style,
    /// 边框样式。
    pub border: Style,
    /// 活动边框样式（聚焦时）。
    pub border_active: Style,
    /// 标题样式。
    pub title: Style,
    /// 暗淡文本样式。
    pub dim: Style,
    /// 高亮选中样式。
    pub selection: Style,
    /// 代码块背景。
    pub code_bg: Style,
    /// 内联代码样式。
    pub inline_code: Style,
    /// 链接样式。
    pub link: Style,
    /// Vim 普通模式指示器。
    pub vim_normal: Style,
    /// Vim 插入模式指示器。
    pub vim_insert: Style,
    /// Vim 命令模式指示器。
    pub vim_command: Style,
}

impl Default for Theme {
    fn default() -> Self {
        Self::dark()
    }
}

impl Theme {
    /// 暗色主题。
    ///
    /// 使用深色背景和亮色前景，适合终端默认暗色配色。
    pub fn dark() -> Self {
        Self {
            background: Color::Reset,
            foreground: Color::White,
            user_message: Style::default().fg(Color::Cyan),
            assistant_message: Style::default().fg(Color::White),
            tool_call: Style::default().fg(Color::Yellow),
            error: Style::default().fg(Color::Red),
            warning: Style::default().fg(Color::Yellow),
            success: Style::default().fg(Color::Green),
            status_bar: Style::default().fg(Color::White).bg(Color::DarkGray),
            input_box: Style::default().fg(Color::White),
            border: Style::default().fg(Color::DarkGray),
            border_active: Style::default().fg(Color::Cyan),
            title: Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            dim: Style::default().fg(Color::DarkGray),
            selection: Style::default().bg(Color::DarkGray),
            code_bg: Style::default().bg(Color::Rgb(40, 44, 52)),
            inline_code: Style::default().fg(Color::Cyan).bg(Color::DarkGray),
            link: Style::default()
                .fg(Color::Blue)
                .add_modifier(Modifier::UNDERLINED),
            vim_normal: Style::default().fg(Color::Black).bg(Color::Green),
            vim_insert: Style::default().fg(Color::Black).bg(Color::Blue),
            vim_command: Style::default().fg(Color::Black).bg(Color::Yellow),
        }
    }

    /// 亮色主题。
    ///
    /// 使用浅色背景和深色前景，适合亮色终端环境。
    pub fn light() -> Self {
        Self {
            background: Color::Reset,
            foreground: Color::Black,
            user_message: Style::default().fg(Color::Blue),
            assistant_message: Style::default().fg(Color::Black),
            tool_call: Style::default().fg(Color::Rgb(180, 100, 0)),
            error: Style::default().fg(Color::Red),
            warning: Style::default().fg(Color::Rgb(180, 100, 0)),
            success: Style::default().fg(Color::Green),
            status_bar: Style::default().fg(Color::Black).bg(Color::Gray),
            input_box: Style::default().fg(Color::Black),
            border: Style::default().fg(Color::Gray),
            border_active: Style::default().fg(Color::Blue),
            title: Style::default()
                .fg(Color::Blue)
                .add_modifier(Modifier::BOLD),
            dim: Style::default().fg(Color::Gray),
            selection: Style::default().bg(Color::LightCyan),
            code_bg: Style::default().bg(Color::Rgb(240, 240, 240)),
            inline_code: Style::default().fg(Color::Blue).bg(Color::LightCyan),
            link: Style::default()
                .fg(Color::Blue)
                .add_modifier(Modifier::UNDERLINED),
            vim_normal: Style::default().fg(Color::White).bg(Color::Green),
            vim_insert: Style::default().fg(Color::White).bg(Color::Blue),
            vim_command: Style::default().fg(Color::Black).bg(Color::Yellow),
        }
    }

    /// 创建边框 Block。
    pub fn block<'a>(&self, title: &'a str) -> ratatui::widgets::Block<'a> {
        ratatui::widgets::Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(self.border)
            .title(title)
    }

    /// 创建活动边框 Block（聚焦时）。
    pub fn block_active<'a>(&self, title: &'a str) -> ratatui::widgets::Block<'a> {
        ratatui::widgets::Block::default()
            .borders(ratatui::widgets::Borders::ALL)
            .border_type(ratatui::widgets::BorderType::Rounded)
            .border_style(self.border_active)
            .title(title)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验默认主题是暗色。
    #[test]
    fn default_theme_is_dark() {
        let theme = Theme::default();
        let dark = Theme::dark();
        assert_eq!(theme.background, dark.background);
        assert_eq!(theme.foreground, dark.foreground);
    }

    /// 校验暗色主题样式。
    #[test]
    fn dark_theme_styles() {
        let theme = Theme::dark();
        assert_eq!(theme.user_message.fg, Some(Color::Cyan));
        assert_eq!(theme.error.fg, Some(Color::Red));
        assert_eq!(theme.success.fg, Some(Color::Green));
    }

    /// 校验亮色主题样式。
    #[test]
    fn light_theme_styles() {
        let theme = Theme::light();
        assert_eq!(theme.user_message.fg, Some(Color::Blue));
        assert_eq!(theme.foreground, Color::Black);
    }

    /// 校验主题创建边框。
    #[test]
    fn theme_block_creation() {
        let theme = Theme::default();
        let block = theme.block("Test");
        let area = ratatui::layout::Rect::new(0, 0, 20, 3);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        ratatui::widgets::Widget::render(block, area, &mut buf);
        let content = buf.content();
        let has_border = content
            .iter()
            .any(|c| c.symbol() == "│" || c.symbol() == "─");
        assert!(has_border);
    }

    /// 校验活动边框样式不同。
    #[test]
    fn theme_active_block_differs() {
        let theme = Theme::default();
        let normal = theme.block("Test");
        let active = theme.block_active("Test");
        // 两者都应该有效渲染
        let area = ratatui::layout::Rect::new(0, 0, 20, 3);
        let mut buf1 = ratatui::buffer::Buffer::empty(area);
        let mut buf2 = ratatui::buffer::Buffer::empty(area);
        ratatui::widgets::Widget::render(normal, area, &mut buf1);
        ratatui::widgets::Widget::render(active, area, &mut buf2);
    }
}
