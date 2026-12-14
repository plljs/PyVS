//! 会话提示组件。
//!
//! 提供会话相关的提示和建议。

use crate::{TextStyle, TuiColor, UiNode};

/// 提示类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintType {
    /// 信息提示。
    Info,
    /// 建议。
    Suggestion,
    /// 警告。
    Warning,
    /// 成功。
    Success,
}

impl HintType {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            HintType::Info => TuiColor::Suggestion,
            HintType::Suggestion => TuiColor::Suggestion,
            HintType::Warning => TuiColor::Warning,
            HintType::Success => TuiColor::Success,
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            HintType::Info => "ℹ",
            HintType::Suggestion => "💡",
            HintType::Warning => "⚠",
            HintType::Success => "✓",
        }
    }
}

/// 会话提示。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionHint {
    /// 提示类型。
    pub hint_type: HintType,
    /// 消息。
    pub message: String,
    /// 操作标签（可选）。
    pub action_label: Option<String>,
}

impl SessionHint {
    /// 创建提示。
    pub fn new(hint_type: HintType, message: impl Into<String>) -> Self {
        Self {
            hint_type,
            message: message.into(),
            action_label: None,
        }
    }

    /// 设置操作标签。
    pub fn with_action(mut self, label: impl Into<String>) -> Self {
        self.action_label = Some(label.into());
        self
    }
}

/// 会话提示状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionHintState {
    /// 当前提示。
    pub hints: Vec<SessionHint>,
    /// 是否显示。
    pub visible: bool,
}

impl SessionHintState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            hints: Vec::new(),
            visible: true,
        }
    }

    /// 添加提示。
    pub fn add(&mut self, hint: SessionHint) {
        self.hints.push(hint);
    }

    /// 清空。
    pub fn clear(&mut self) {
        self.hints.clear();
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.visible || self.hints.is_empty() {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        for hint in &self.hints {
            let mut parts = vec![
                UiNode::styled_text(
                    format!("{} ", hint.hint_type.icon()),
                    TextStyle::color(hint.hint_type.color()),
                ),
                UiNode::styled_text(&hint.message, TextStyle::default()),
            ];

            if let Some(ref action) = hint.action_label {
                parts.push(UiNode::styled_text(
                    format!(" [{}]", action),
                    TextStyle::color(TuiColor::Suggestion),
                ));
            }

            rows.push(UiNode::row(parts));
        }
        UiNode::column(rows)
    }
}

impl Default for SessionHintState {
    fn default() -> Self {
        Self::new()
    }
}

/// 预定义的会话提示。
pub fn compact_suggestion() -> SessionHint {
    SessionHint::new(
        HintType::Suggestion,
        "Context is getting large. Consider compacting to save tokens.",
    )
    .with_action("/compact")
}

pub fn new_conversation_suggestion() -> SessionHint {
    SessionHint::new(
        HintType::Suggestion,
        "Context is nearly full. Start a new conversation for best results.",
    )
    .with_action("/new")
}

pub fn cost_warning(threshold: f64) -> SessionHint {
    SessionHint::new(
        HintType::Warning,
        poem_i18n::t_with_params(
            "tui.text.62b33458fb89",
            &[("p0", &format!("{:.2}", threshold))],
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hint_type_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(HintType::Info.icon(), "ℹ");
        assert_eq!(HintType::Success.icon(), "✓");
    }

    #[test]
    fn session_hint_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let hint = SessionHint::new(HintType::Info, "Test message");
        assert_eq!(hint.message, "Test message");
    }

    #[test]
    fn session_hint_with_action() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let hint = SessionHint::new(HintType::Suggestion, "Do something").with_action("Click here");
        assert_eq!(hint.action_label.as_deref(), Some("Click here"));
    }

    #[test]
    fn session_hint_state() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SessionHintState::new();
        state.add(SessionHint::new(HintType::Info, "Test"));
        assert_eq!(state.hints.len(), 1);
    }

    #[test]
    fn session_hint_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SessionHintState::new();
        state.add(compact_suggestion());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("compacting"));
        assert!(output.contains("/compact"));
    }

    #[test]
    fn predefined_hints() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let hint = cost_warning(10.0);
        assert!(hint.message.contains("$10"));
    }
}
