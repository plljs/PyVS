//! 输出风格选择器。
//!
//! 提供不同输出风格的切换：简洁、详细、专家等。

use crate::{TextStyle, TuiColor, UiNode};

/// 输出风格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputStyle {
    /// 风格 ID。
    pub id: String,
    /// 显示名称。
    pub name: String,
    /// 描述。
    pub description: String,
    /// 图标。
    pub icon: &'static str,
}

impl OutputStyle {
    /// 创建风格。
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
        icon: &'static str,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            description: description.into(),
            icon,
        }
    }
}

/// 输出风格选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct OutputStyleState {
    /// 可用风格。
    pub styles: Vec<OutputStyle>,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否打开选择器。
    pub open: bool,
    /// 是否已取消。
    pub cancelled: bool,
}

impl OutputStyleState {
    /// 创建输出风格选择器。
    pub fn new() -> Self {
        Self {
            styles: default_output_styles(),
            selected: 0,
            open: false,
            cancelled: false,
        }
    }

    /// 打开选择器。
    pub fn open(&mut self) {
        self.open = true;
        self.cancelled = false;
    }

    /// 关闭选择器。
    pub fn close(&mut self) {
        self.open = false;
    }

    /// 当前风格。
    pub fn current(&self) -> Option<&OutputStyle> {
        self.styles.get(self.selected)
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.styles.len() {
            self.selected += 1;
        }
    }

    /// 确认选择。
    pub fn confirm(&mut self) {
        self.open = false;
    }

    /// 取消。
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.open = false;
    }

    /// 设置风格 ID。
    pub fn set_by_id(&mut self, id: &str) {
        if let Some(idx) = self.styles.iter().position(|s| s.id == id) {
            self.selected = idx;
        }
    }

    /// 渲染摘要。
    pub fn render_summary(&self) -> UiNode {
        if let Some(style) = self.current() {
            UiNode::row(vec![
                UiNode::styled_text(format!("{} ", style.icon), TextStyle::default()),
                UiNode::styled_text(&style.name, TextStyle::default()),
            ])
        } else {
            UiNode::EmptyLine
        }
    }

    /// 渲染选择器。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.bfb0d150169d"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, style) in self.styles.iter().enumerate() {
            let selected = i == self.selected;
            let prefix = if selected { "> " } else { "  " };
            let item_style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, item_style.clone()),
                UiNode::styled_text(style.icon, TextStyle::default()),
                UiNode::styled_text(" ", TextStyle::default()),
                UiNode::styled_text(&style.name, item_style),
                UiNode::styled_text(format!("  {}", style.description), TextStyle::dim()),
            ]));
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.theme.controls"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

/// 默认输出风格。
pub fn default_output_styles() -> Vec<OutputStyle> {
    vec![
        OutputStyle::new("concise", "Concise", "Brief, to-the-point responses", "⚡"),
        OutputStyle::new("balanced", "Balanced", "Balanced detail level", "⚖️"),
        OutputStyle::new("detailed", "Detailed", "Thorough explanations", "📖"),
        OutputStyle::new("expert", "Expert", "Technical depth for experts", "🔬"),
    ]
}

impl Default for OutputStyleState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_style_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = OutputStyleState::new();
        assert!(state.styles.len() >= 3);
        assert!(!state.open);
    }

    #[test]
    fn output_style_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = OutputStyleState::new();
        state.open();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn output_style_confirm() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = OutputStyleState::new();
        state.open();
        state.selected = 2;
        state.confirm();
        assert!(!state.open);
        assert_eq!(state.current().unwrap().id, "detailed");
    }

    #[test]
    fn output_style_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = OutputStyleState::new();
        state.open();
        state.cancel();
        assert!(state.cancelled);
        assert!(!state.open);
    }

    #[test]
    fn output_style_set_by_id() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = OutputStyleState::new();
        state.set_by_id("expert");
        assert_eq!(state.selected, 3);
    }

    #[test]
    fn output_style_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = OutputStyleState::new();
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 15).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Output Style"));
        assert!(output.contains("Concise"));
        assert!(output.contains("Detailed"));
    }
}
