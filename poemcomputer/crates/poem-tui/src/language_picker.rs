//! 语言选择器。
//!
//! 提供 UI 语言切换功能。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{Locale, normalize_language_code, set_language, t};

/// 语言定义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageDef {
    /// 语言代码。
    pub code: String,
    /// 显示名称。
    pub name: String,
    /// 本地名称。
    pub native_name: String,
}

impl LanguageDef {
    /// 创建语言。
    pub fn new(
        code: impl Into<String>,
        name: impl Into<String>,
        native_name: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            name: name.into(),
            native_name: native_name.into(),
        }
    }
}

/// 语言选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct LanguagePickerState {
    /// 可用语言。
    pub languages: Vec<LanguageDef>,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否打开。
    pub open: bool,
    /// 是否已取消。
    pub cancelled: bool,
}

impl LanguagePickerState {
    /// 创建语言选择器。
    pub fn new() -> Self {
        Self {
            languages: default_languages(),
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

    /// 当前语言。
    pub fn current(&self) -> Option<&LanguageDef> {
        self.languages.get(self.selected)
    }

    /// 设置语言代码。
    pub fn set_by_code(&mut self, code: &str) {
        let normalized = normalize_language_code(code);
        if let Some(idx) = self
            .languages
            .iter()
            .position(|language| normalize_language_code(&language.code) == normalized)
        {
            self.selected = idx;
        }
    }

    /// 创建并定位到当前配置语言的选择器。
    pub fn for_locale(locale: &str) -> Self {
        let mut state = Self::new();
        state.set_by_code(locale);
        state
    }

    /// 返回确认后的规范语言代码。
    pub fn confirmed_locale(&self) -> Option<String> {
        (!self.cancelled)
            .then(|| {
                self.current()
                    .map(|language| normalize_language_code(&language.code))
            })
            .flatten()
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.languages.len() {
            self.selected += 1;
        }
    }

    /// 确认选择。
    pub fn confirm(&mut self) {
        self.open = false;
        if let Some(language) = self.current() {
            if let Some(locale) = Locale::from_code(&language.code) {
                set_language(locale);
            }
        }
    }

    /// 取消。
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.open = false;
    }

    /// 渲染摘要。
    pub fn render_summary(&self) -> UiNode {
        if let Some(lang) = self.current() {
            UiNode::styled_text(&lang.name, TextStyle::default())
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
            t("languagePicker.title"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for (i, lang) in self.languages.iter().enumerate() {
            let selected = i == self.selected;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(&lang.name, style),
                UiNode::styled_text(format!(" ({})", lang.native_name), TextStyle::dim()),
            ]));
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            t("languagePicker.footer"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

/// 默认语言列表。
pub fn default_languages() -> Vec<LanguageDef> {
    vec![
        LanguageDef::new("en-US", "English", "English"),
        LanguageDef::new("zh-CN", "Chinese (Simplified)", "简体中文"),
    ]
}

impl Default for LanguagePickerState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_picker_new() {
        let state = LanguagePickerState::new();
        assert_eq!(state.languages, default_languages());
        assert!(!state.open);
    }

    #[test]
    fn language_picker_navigation() {
        let mut state = LanguagePickerState::new();
        state.open();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn language_picker_set_by_code() {
        let mut state = LanguagePickerState::new();
        let initial_selection = state.selected;
        state.set_by_code("ja");
        assert_eq!(state.selected, initial_selection);
    }

    #[test]
    fn language_picker_confirm() {
        let mut state = LanguagePickerState::new();
        state.open();
        state.selected = 1;
        state.confirm();
        assert!(!state.open);
        assert_eq!(state.current().unwrap().code, "zh-CN");
    }

    #[test]
    fn language_picker_cancel() {
        let mut state = LanguagePickerState::new();
        state.open();
        state.cancel();
        assert!(state.cancelled);
    }

    #[test]
    fn language_picker_render() {
        let mut state = LanguagePickerState::new();
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(
            output.contains("Select Language") || output.contains("选择语言"),
            "rendered language picker: {output:?}"
        );
        assert!(output.contains("English"));
        assert!(output.contains("简体中文"));
    }

    #[test]
    fn default_languages_exist() {
        let langs = default_languages();
        assert!(langs.iter().any(|l| l.code == "en-US"));
        assert!(langs.iter().any(|l| l.code == "zh-CN"));
    }
}
