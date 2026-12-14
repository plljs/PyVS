//! Status bar widget for ratatui.
//!
//! Renders model name, token usage, session duration, permission mode,
//! and tool execution status in a single-line bar.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

use crate::app_state::{AppState, PermissionMode};
use crate::views::theme::Theme;
use poem_i18n::{I18nCatalog, Locale, get_language};

/// Status bar state.
#[derive(Debug, Clone)]
pub struct StatusBar {
    /// Current model name.
    pub model_name: String,
    /// Token usage display string.
    pub token_usage: String,
    /// Cost display string.
    pub cost: String,
    /// Permission mode.
    pub permission_mode: PermissionMode,
    /// Whether the app is busy (thinking/tool running).
    pub busy: bool,
    /// Current tool name if running.
    pub active_tool: Option<String>,
    /// Session elapsed time display.
    pub session_duration: String,
    /// Error message if any.
    pub error: Option<String>,
    /// Whether fast mode is enabled.
    pub fast_mode: bool,
}

impl Default for StatusBar {
    fn default() -> Self {
        Self {
            model_name: String::new(),
            token_usage: String::new(),
            cost: String::new(),
            permission_mode: PermissionMode::Normal,
            busy: false,
            active_tool: None,
            session_duration: String::new(),
            error: None,
            fast_mode: false,
        }
    }
}

impl StatusBar {
    /// Create from existing `AppState`.
    pub fn from_app_state(app: &AppState) -> Self {
        Self {
            model_name: app.current_model.display_name.clone(),
            token_usage: app.token_usage.format_tokens(),
            cost: app.token_usage.format_cost(),
            permission_mode: app.permission_mode,
            busy: app.busy,
            active_tool: None,
            session_duration: String::new(),
            error: app.error.clone(),
            fast_mode: app.fast_mode,
        }
    }

    /// Render the status bar into a single-line area.
    pub fn render_widget(&self, area: Rect, buf: &mut Buffer, theme: &Theme) {
        self.render_widget_for_locale(area, buf, theme, get_language());
    }

    /// Render the status bar using an explicit locale.
    pub fn render_widget_for_locale(
        &self,
        area: Rect,
        buf: &mut Buffer,
        theme: &Theme,
        locale: Locale,
    ) {
        let catalog = I18nCatalog::builtin();
        let mut spans: Vec<Span<'_>> = Vec::new();

        // Model name
        spans.push(Span::styled(
            format!(" {} ", self.model_name),
            theme.status_bar,
        ));

        // Permission mode
        let permission_label = match self.permission_mode {
            PermissionMode::Normal => catalog.t(locale, "tui.status.permission.normal"),
            PermissionMode::Auto => catalog.t(locale, "tui.status.permission.auto"),
            PermissionMode::Trust => catalog.t(locale, "tui.status.permission.trust"),
            PermissionMode::Yolo => catalog.t(locale, "tui.status.permission.yolo"),
        };
        spans.push(Span::styled(
            format!(" {} {} ", self.permission_mode.icon(), permission_label),
            theme.status_bar,
        ));

        // Fast mode
        if self.fast_mode {
            spans.push(Span::styled(
                format!(" {} ", catalog.t(locale, "tui.status.fast")),
                theme.status_bar.fg(ratatui::style::Color::Cyan),
            ));
        }

        // Token usage
        if !self.token_usage.is_empty() {
            spans.push(Span::styled(
                format!(" {} ", self.token_usage),
                theme.status_bar,
            ));
            spans.push(Span::styled(format!("{} ", self.cost), theme.status_bar));
        }

        // Session duration
        if !self.session_duration.is_empty() {
            spans.push(Span::styled(
                format!("{} ", self.session_duration),
                theme.status_bar,
            ));
        }

        // Active tool
        if let Some(ref tool) = self.active_tool {
            spans.push(Span::styled(
                format!(" {} ", tool),
                theme.status_bar.fg(ratatui::style::Color::Yellow),
            ));
        }

        // Busy indicator
        if self.busy {
            spans.push(Span::styled(
                " ⟳ ",
                theme.status_bar.fg(ratatui::style::Color::Cyan),
            ));
        }

        // Error
        if let Some(ref err) = self.error {
            spans.push(Span::styled(
                format!(" ✗ {} ", err),
                theme.status_bar.fg(ratatui::style::Color::Red),
            ));
        }

        let line = Line::from(spans);
        // 用背景色填充区域
        for x in area.left()..area.right() {
            for y in area.top()..area.bottom() {
                buf.set_style(Rect::new(x, y, 1, 1), theme.status_bar);
            }
        }
        // 渲染行内容
        buf.set_line(area.x, area.y, &line, area.width);
    }
}

/// Widget implementation for status bar.
impl Widget for &StatusBar {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let theme = Theme::default();
        self.render_widget(area, buf, &theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::{AppState, ModelInfo, TokenUsage};

    #[test]
    fn status_bar_renders_all_fields() {
        let mut app = AppState::new();
        app.current_model = ModelInfo::new("claude-opus-4", "Claude Opus 4");
        app.token_usage = TokenUsage {
            input_tokens: 1500,
            output_tokens: 500,
            total_cost: 0.05,
            ..Default::default()
        };
        app.permission_mode = PermissionMode::Auto;
        app.fast_mode = true;

        let bar = StatusBar::from_app_state(&app);
        assert_eq!(bar.model_name, "Claude Opus 4");
        assert_eq!(bar.permission_mode, PermissionMode::Auto);
        assert!(bar.fast_mode);
        assert!(!bar.token_usage.is_empty());
    }

    #[test]
    fn status_bar_busy_indicator() {
        let mut app = AppState::new();
        app.busy = true;
        let bar = StatusBar::from_app_state(&app);
        assert!(bar.busy);
    }

    #[test]
    fn status_bar_error_display() {
        let mut app = AppState::new();
        app.error = Some("Connection failed".to_string());
        let bar = StatusBar::from_app_state(&app);
        assert_eq!(bar.error, Some("Connection failed".to_string()));
    }

    #[test]
    fn status_bar_default_empty() {
        let bar = StatusBar::default();
        assert!(bar.model_name.is_empty());
        assert!(!bar.busy);
        assert!(bar.error.is_none());
    }
}
