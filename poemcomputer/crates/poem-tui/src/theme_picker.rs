//! 主题选择器。
//!
//! 提供主题切换 UI，支持预览和自定义主题。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 主题定义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// 主题 ID。
    pub id: String,
    /// 显示名称。
    pub name: String,
    /// 描述。
    pub description: Option<String>,
    /// 是否为暗色主题。
    pub is_dark: bool,
    /// 预览色（主色调）。
    pub accent_color: TuiColor,
}

impl Theme {
    /// 创建主题。
    pub fn new(id: impl Into<String>, name: impl Into<String>, is_dark: bool) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: None,
            is_dark,
            accent_color: TuiColor::Suggestion,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// 设置强调色。
    pub fn with_accent(mut self, color: TuiColor) -> Self {
        self.accent_color = color;
        self
    }
}

/// 主题选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ThemePickerState {
    /// 可用主题列表。
    pub themes: Vec<Theme>,
    /// 当前选中索引。
    pub selected: usize,
    /// 当前活跃主题 ID。
    pub active_theme_id: Option<String>,
    /// 是否已取消。
    pub cancelled: bool,
    /// 是否已完成。
    pub done: bool,
    /// 已选择的主题 ID。
    pub selected_theme_id: Option<String>,
}

impl ThemePickerState {
    /// 创建主题选择器。
    pub fn new(themes: Vec<Theme>) -> Self {
        Self {
            themes,
            selected: 0,
            active_theme_id: None,
            cancelled: false,
            done: false,
            selected_theme_id: None,
        }
    }

    /// 设置当前活跃主题。
    pub fn with_active(mut self, id: impl Into<String>) -> Self {
        let id = id.into();
        if let Some(idx) = self.themes.iter().position(|t| t.id == id) {
            self.selected = idx;
        }
        self.active_theme_id = Some(id);
        self
    }

    /// 当前主题。
    pub fn current_theme(&self) -> Option<&Theme> {
        self.themes.get(self.selected)
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.themes.len() {
            self.selected += 1;
        }
    }

    /// 确认选择。
    pub fn confirm(&mut self) {
        if let Some(theme) = self.themes.get(self.selected) {
            self.selected_theme_id = Some(theme.id.clone());
            self.done = true;
        }
    }

    /// 取消。
    pub fn cancel(&mut self) {
        self.cancelled = true;
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if self.done || self.cancelled {
            return;
        }
        match event.code {
            crate::KeyCode::Escape => self.cancel(),
            crate::KeyCode::Up => self.move_up(),
            crate::KeyCode::Down => self.move_down(),
            crate::KeyCode::Enter => self.confirm(),
            _ => {}
        }
    }

    /// 渲染主题选择器。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染主题选择器。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        if self.cancelled {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.theme.selectTitle"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.done {
            if let Some(ref id) = self.selected_theme_id {
                let theme_name = self
                    .themes
                    .iter()
                    .find(|t| &t.id == id)
                    .map(|t| t.name.as_str())
                    .unwrap_or(id);
                rows.push(UiNode::styled_text(
                    catalog.t_with_params(locale, "tui.theme.selected", &[("name", theme_name)]),
                    TextStyle::color(TuiColor::Success),
                ));
            }
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.theme.closeHint"),
                TextStyle::dim(),
            ));
            return UiNode::column(rows);
        }

        for (i, theme) in self.themes.iter().enumerate() {
            let selected = i == self.selected;
            let is_active = self
                .active_theme_id
                .as_ref()
                .map(|id| id == &theme.id)
                .unwrap_or(false);

            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            let mode_key = if theme.is_dark {
                "tui.theme.dark"
            } else {
                "tui.theme.light"
            };
            let mut parts = vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(&theme.name, style),
                UiNode::styled_text(
                    format!(" ({})", catalog.t(locale, mode_key)),
                    TextStyle::dim(),
                ),
            ];

            if is_active {
                parts.push(UiNode::styled_text(
                    " ●",
                    TextStyle::color(TuiColor::Success),
                ));
            }
            parts.push(UiNode::styled_text(
                " ■",
                TextStyle::color(theme.accent_color),
            ));
            rows.push(UiNode::row(parts));

            if selected && let Some(desc) = &theme.description {
                rows.push(UiNode::styled_text(
                    format!("    {}", desc),
                    TextStyle::dim(),
                ));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.theme.controls"),
            TextStyle::dim(),
        ));
        UiNode::column(rows)
    }
}

/// 创建默认主题列表。
pub fn default_themes() -> Vec<Theme> {
    vec![
        Theme::new("dark", "Dark", true)
            .with_description("Default dark theme")
            .with_accent(TuiColor::AnsiCyan),
        Theme::new("light", "Light", false)
            .with_description("Light theme for bright environments")
            .with_accent(TuiColor::AnsiBlue),
        Theme::new("solarized-dark", "Solarized Dark", true)
            .with_description("Solarized dark color scheme")
            .with_accent(TuiColor::AnsiMagenta),
        Theme::new("solarized-light", "Solarized Light", false)
            .with_description("Solarized light color scheme")
            .with_accent(TuiColor::AnsiYellow),
        Theme::new("monokai", "Monokai", true)
            .with_description("Monokai color scheme")
            .with_accent(TuiColor::AnsiMagenta),
        Theme::new("dracula", "Dracula", true)
            .with_description("Dracula color scheme")
            .with_accent(TuiColor::AnsiMagenta),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_themes() -> Vec<Theme> {
        vec![
            Theme::new("dark", "Dark", true).with_description("Dark theme"),
            Theme::new("light", "Light", false).with_description("Light theme"),
            Theme::new("custom", "Custom", true)
                .with_description("Custom theme")
                .with_accent(TuiColor::AnsiMagenta),
        ]
    }

    #[test]
    fn theme_builder() {
        let theme = Theme::new("test", "Test", true)
            .with_description("A test theme")
            .with_accent(TuiColor::AnsiCyan);
        assert_eq!(theme.id, "test");
        assert_eq!(theme.name, "Test");
        assert!(theme.is_dark);
        assert!(theme.description.is_some());
    }

    #[test]
    fn theme_picker_new() {
        let state = ThemePickerState::new(sample_themes());
        assert_eq!(state.themes.len(), 3);
        assert_eq!(state.selected, 0);
        assert!(!state.done);
    }

    #[test]
    fn theme_picker_active() {
        let state = ThemePickerState::new(sample_themes()).with_active("light");
        assert_eq!(state.selected, 1);
        assert_eq!(state.active_theme_id.as_deref(), Some("light"));
    }

    #[test]
    fn theme_picker_navigation() {
        let mut state = ThemePickerState::new(sample_themes());
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn theme_picker_confirm() {
        let mut state = ThemePickerState::new(sample_themes());
        state.selected = 2;
        state.confirm();
        assert!(state.done);
        assert_eq!(state.selected_theme_id.as_deref(), Some("custom"));
    }

    #[test]
    fn theme_picker_cancel() {
        let mut state = ThemePickerState::new(sample_themes());
        state.cancel();
        assert!(state.cancelled);
    }

    #[test]
    fn theme_picker_render() {
        let state = ThemePickerState::new(sample_themes());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Select Theme"));
        assert!(output.contains("Dark"));
        assert!(output.contains("Light"));
    }

    #[test]
    fn theme_picker_render_done() {
        let mut state = ThemePickerState::new(sample_themes());
        state.confirm();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Theme:"));
    }

    #[test]
    fn default_themes_exist() {
        let themes = default_themes();
        assert!(themes.len() >= 5);
        assert!(themes.iter().any(|t| t.id == "dark"));
        assert!(themes.iter().any(|t| t.id == "light"));
    }
}
