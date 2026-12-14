//! 快捷键警告组件。
//!
//! 提供快捷键冲突和问题的警告显示。

use crate::{TextStyle, TuiColor, UiNode};

/// 警告级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarningLevel {
    /// 信息。
    Info,
    /// 警告。
    Warning,
    /// 错误。
    Error,
}

impl WarningLevel {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            WarningLevel::Info => TuiColor::Suggestion,
            WarningLevel::Warning => TuiColor::Warning,
            WarningLevel::Error => TuiColor::Error,
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            WarningLevel::Info => "ℹ",
            WarningLevel::Warning => "⚠",
            WarningLevel::Error => "✗",
        }
    }
}

/// 快捷键警告。
#[derive(Debug, Clone, PartialEq)]
pub struct KeybindingWarning {
    /// 警告级别。
    pub level: WarningLevel,
    /// 快捷键。
    pub key: String,
    /// 消息。
    pub message: String,
}

impl KeybindingWarning {
    /// 创建警告。
    pub fn new(level: WarningLevel, key: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            level,
            key: key.into(),
            message: message.into(),
        }
    }
}

/// 快捷键警告状态。
#[derive(Debug, Clone, PartialEq)]
pub struct KeybindingWarningState {
    /// 警告列表。
    pub warnings: Vec<KeybindingWarning>,
    /// 是否显示。
    pub visible: bool,
}

impl KeybindingWarningState {
    /// 创建警告状态。
    pub fn new() -> Self {
        Self {
            warnings: Vec::new(),
            visible: true,
        }
    }

    /// 添加警告。
    pub fn add(&mut self, warning: KeybindingWarning) {
        self.warnings.push(warning);
    }

    /// 清空警告。
    pub fn clear(&mut self) {
        self.warnings.clear();
    }

    /// 是否有警告。
    pub fn has_warnings(&self) -> bool {
        !self.warnings.is_empty()
    }

    /// 渲染警告。
    pub fn render(&self) -> UiNode {
        if !self.visible || self.warnings.is_empty() {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.d8bddfdfd2a2"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        for warning in &self.warnings {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(
                    format!("{} ", warning.level.icon()),
                    TextStyle::color(warning.level.color()),
                ),
                UiNode::styled_text(
                    format!("[{}]", warning.key),
                    TextStyle::color(TuiColor::Suggestion),
                ),
                UiNode::styled_text(" ", TextStyle::default()),
                UiNode::styled_text(&warning.message, TextStyle::default()),
            ]));
        }

        UiNode::column(rows)
    }
}

impl Default for KeybindingWarningState {
    fn default() -> Self {
        Self::new()
    }
}

/// 验证错误。
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationError {
    /// 字段名。
    pub field: String,
    /// 错误消息。
    pub message: String,
}

impl ValidationError {
    /// 创建验证错误。
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

/// 验证错误列表状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationErrorsState {
    /// 错误列表。
    pub errors: Vec<ValidationError>,
}

impl ValidationErrorsState {
    /// 创建。
    pub fn new() -> Self {
        Self { errors: Vec::new() }
    }

    /// 添加错误。
    pub fn add(&mut self, error: ValidationError) {
        self.errors.push(error);
    }

    /// 是否有错误。
    pub fn has_errors(&self) -> bool {
        !self.errors.is_empty()
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if self.errors.is_empty() {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        for error in &self.errors {
            rows.push(UiNode::row(vec![
                UiNode::styled_text("✗ ", TextStyle::color(TuiColor::Error)),
                UiNode::styled_text(
                    format!("{}: ", error.field),
                    TextStyle::color(TuiColor::Suggestion),
                ),
                UiNode::styled_text(&error.message, TextStyle::default()),
            ]));
        }
        UiNode::column(rows)
    }
}

impl Default for ValidationErrorsState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warning_level_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(WarningLevel::Info.icon(), "ℹ");
        assert_eq!(WarningLevel::Error.icon(), "✗");
    }

    #[test]
    fn keybinding_warning_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = KeybindingWarningState::new();
        assert!(!state.has_warnings());
    }

    #[test]
    fn keybinding_warning_add() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = KeybindingWarningState::new();
        state.add(KeybindingWarning::new(
            WarningLevel::Warning,
            "Ctrl+C",
            "Conflicts with exit",
        ));
        assert!(state.has_warnings());
    }

    #[test]
    fn keybinding_warning_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = KeybindingWarningState::new();
        state.add(KeybindingWarning::new(
            WarningLevel::Warning,
            "Ctrl+S",
            "Already bound to save",
        ));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Ctrl+S"));
        assert!(output.contains("Already bound"));
    }

    #[test]
    fn validation_errors() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ValidationErrorsState::new();
        state.add(ValidationError::new("email", "Invalid email format"));
        assert!(state.has_errors());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("email"));
        assert!(output.contains("Invalid"));
    }
}
