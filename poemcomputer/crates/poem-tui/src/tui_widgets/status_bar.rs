//! 状态栏组件。
//!
//! 渲染单行状态栏，显示模型名称、令牌使用量、权限模式等信息。

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};

use crate::app_state::AppState;
use crate::theme::Theme;

/// 状态栏组件。
///
/// 纯渲染组件，不持有状态。
pub struct StatusBar;

impl StatusBar {
    /// 渲染状态栏。
    ///
    /// `area` 是渲染区域；`app_state` 是应用状态；`theme` 是主题。
    pub fn render(area: Rect, buf: &mut Buffer, app_state: &AppState, theme: &Theme) {
        let mut spans = Vec::new();

        // 模型名称
        spans.push(Span::styled(
            format!(" {} ", app_state.current_model.display_name),
            theme.status_bar,
        ));

        // 权限模式
        spans.push(Span::styled(
            format!(
                " {} {} ",
                app_state.permission_mode.icon(),
                poem_i18n::t_label(app_state.permission_mode.label())
            ),
            theme.status_bar,
        ));

        // 快速模式
        if app_state.fast_mode {
            spans.push(Span::styled(
                " fast ",
                theme.status_bar.fg(ratatui::style::Color::Cyan),
            ));
        }

        // 令牌使用量
        if app_state.token_usage.total() > 0 {
            spans.push(Span::styled(
                format!(" {} ", app_state.token_usage.format_tokens()),
                theme.status_bar,
            ));
            spans.push(Span::styled(
                format!("{} ", app_state.token_usage.format_cost()),
                theme.status_bar,
            ));
        }

        // 忙碌指示器
        if app_state.busy {
            spans.push(Span::styled(
                " ⟳ ",
                theme.status_bar.fg(ratatui::style::Color::Cyan),
            ));
        }

        // 沙箱指示器
        if app_state.in_sandbox {
            spans.push(Span::styled(
                " [sandbox] ",
                theme.status_bar.fg(ratatui::style::Color::Green),
            ));
        }

        // 错误
        if let Some(ref err) = app_state.error {
            spans.push(Span::styled(
                format!(" ✗ {err} "),
                theme.status_bar.fg(ratatui::style::Color::Red),
            ));
        }

        let line = Line::from(spans);

        // 填充背景色
        for x in area.left()..area.right() {
            for y in area.top()..area.bottom() {
                buf.set_style(Rect::new(x, y, 1, 1), theme.status_bar);
            }
        }

        buf.set_line(area.x, area.y, &line, area.width);
    }

    /// 渲染状态栏（简化版，仅显示文本）。
    ///
    /// `area` 是渲染区域；`status_text` 是状态文本；`theme` 是主题。
    pub fn render_simple(area: Rect, buf: &mut Buffer, status_text: &str, theme: &Theme) {
        let line = Line::from(Span::styled(format!(" {status_text} "), theme.status_bar));

        for x in area.left()..area.right() {
            for y in area.top()..area.bottom() {
                buf.set_style(Rect::new(x, y, 1, 1), theme.status_bar);
            }
        }

        buf.set_line(area.x, area.y, &line, area.width);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::{AppState, ModelInfo, TokenUsage};

    /// 校验状态栏渲染不崩溃（默认状态）。
    #[test]
    fn status_bar_renders_default() {
        let app = AppState::new();
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 1);
        let mut buf = Buffer::empty(area);
        StatusBar::render(area, &mut buf, &app, &theme);
    }

    /// 校验状态栏渲染不崩溃（自定义模型）。
    #[test]
    fn status_bar_renders_model() {
        let mut app = AppState::new();
        app.current_model = ModelInfo::new("test-model", "Test Model");
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 1);
        let mut buf = Buffer::empty(area);
        StatusBar::render(area, &mut buf, &app, &theme);
    }

    /// 校验状态栏渲染不崩溃（有令牌使用量）。
    #[test]
    fn status_bar_renders_tokens() {
        let mut app = AppState::new();
        app.token_usage = TokenUsage {
            input_tokens: 1500,
            output_tokens: 500,
            total_cost: 0.05,
            ..Default::default()
        };
        let theme = Theme::default();
        let area = Rect::new(0, 0, 80, 1);
        let mut buf = Buffer::empty(area);
        StatusBar::render(area, &mut buf, &app, &theme);
    }

    /// 校验状态栏渲染不崩溃（忙碌状态）。
    #[test]
    fn status_bar_renders_busy() {
        let mut app = AppState::new();
        app.busy = true;
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 1);
        let mut buf = Buffer::empty(area);
        StatusBar::render(area, &mut buf, &app, &theme);
    }

    /// 校验简化版状态栏渲染不崩溃。
    #[test]
    fn status_bar_render_simple() {
        let theme = Theme::default();
        let area = Rect::new(0, 0, 40, 1);
        let mut buf = Buffer::empty(area);
        StatusBar::render_simple(area, &mut buf, "就绪", &theme);
    }

    /// 校验状态栏渲染不崩溃（错误状态）。
    #[test]
    fn status_bar_renders_error() {
        let mut app = AppState::new();
        app.error = Some("连接失败".to_string());
        let theme = Theme::default();
        let area = Rect::new(0, 0, 60, 1);
        let mut buf = Buffer::empty(area);
        StatusBar::render(area, &mut buf, &app, &theme);
    }
}
