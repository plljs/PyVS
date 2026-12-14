//! Token 警告系统。
//!
//! 提供 token 使用警告、自动压缩提示、升级建议等功能。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 警告级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenWarningLevel {
    /// 正常（<50%）。
    Normal,
    /// 注意（50-70%）。
    Notice,
    /// 警告（70-85%）。
    Warning,
    /// 严重（85-95%）。
    Critical,
    /// 紧急（>95%）。
    Emergency,
}

impl TokenWarningLevel {
    /// 从百分比计算。
    fn from_percentage(pct: f64) -> Self {
        if pct >= 95.0 {
            TokenWarningLevel::Emergency
        } else if pct >= 85.0 {
            TokenWarningLevel::Critical
        } else if pct >= 70.0 {
            TokenWarningLevel::Warning
        } else if pct >= 50.0 {
            TokenWarningLevel::Notice
        } else {
            TokenWarningLevel::Normal
        }
    }

    /// 返回样式。
    pub fn style(self) -> TextStyle {
        match self {
            TokenWarningLevel::Normal => TextStyle::color(TuiColor::Success),
            TokenWarningLevel::Notice => TextStyle::color(TuiColor::Suggestion),
            TokenWarningLevel::Warning => TextStyle::color(TuiColor::Warning),
            TokenWarningLevel::Critical => TextStyle::color(TuiColor::Error),
            TokenWarningLevel::Emergency => TextStyle::color(TuiColor::Error),
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            TokenWarningLevel::Normal => "✓",
            TokenWarningLevel::Notice => "ℹ",
            TokenWarningLevel::Warning => "⚠",
            TokenWarningLevel::Critical => "🔴",
            TokenWarningLevel::Emergency => "🚨",
        }
    }

    /// 返回消息。
    pub fn message(self) -> String {
        self.message_for_locale(get_language())
    }

    /// 返回指定语言的消息。
    pub fn message_for_locale(self, locale: Locale) -> String {
        let catalog = I18nCatalog::builtin();
        match self {
            TokenWarningLevel::Normal => String::new(),
            TokenWarningLevel::Notice => catalog.t(locale, "tokenWarning.level.notice"),
            TokenWarningLevel::Warning => catalog.t(locale, "tokenWarning.level.warning"),
            TokenWarningLevel::Critical => catalog.t(locale, "tokenWarning.level.critical"),
            TokenWarningLevel::Emergency => catalog.t(locale, "tokenWarning.level.emergency"),
        }
    }
}

/// Token 警告状态。
#[derive(Debug, Clone, PartialEq)]
pub struct TokenWarningState {
    /// 当前 token 数。
    pub current_tokens: u64,
    /// 最大 token 数。
    pub max_tokens: u64,
    /// 模型名称。
    pub model: String,
    /// 警告级别。
    pub level: TokenWarningLevel,
    /// 是否已抑制。
    pub suppressed: bool,
    /// 自动压缩是否启用。
    pub auto_compact_enabled: bool,
    /// 升级建议。
    pub upgrade_message: Option<String>,
    /// 建议操作。
    pub suggested_action: Option<TokenWarningAction>,
}

/// 建议操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenWarningAction {
    /// 压缩对话。
    Compact,
    /// 清理上下文。
    Cleanup,
    /// 升级模型。
    Upgrade,
    /// 开始新对话。
    NewConversation,
}

impl TokenWarningAction {
    /// 返回显示标签。
    pub fn label(&self) -> String {
        self.label_for_locale(get_language())
    }

    /// 返回指定语言的显示标签。
    pub fn label_for_locale(&self, locale: Locale) -> String {
        let catalog = I18nCatalog::builtin();
        match self {
            TokenWarningAction::Compact => catalog.t(locale, "tokenWarning.action.compact"),
            TokenWarningAction::Cleanup => catalog.t(locale, "tokenWarning.action.cleanup"),
            TokenWarningAction::Upgrade => catalog.t(locale, "tokenWarning.action.upgrade"),
            TokenWarningAction::NewConversation => {
                catalog.t(locale, "tokenWarning.action.newConversation")
            }
        }
    }
}

impl TokenWarningState {
    /// 创建 token 警告。
    pub fn new(model: impl Into<String>, max_tokens: u64) -> Self {
        Self {
            current_tokens: 0,
            max_tokens,
            model: model.into(),
            level: TokenWarningLevel::Normal,
            suppressed: false,
            auto_compact_enabled: false,
            upgrade_message: None,
            suggested_action: None,
        }
    }

    /// 更新 token 使用。
    pub fn update(&mut self, current: u64) {
        self.current_tokens = current;
        let pct = self.usage_percentage();
        self.level = TokenWarningLevel::from_percentage(pct);

        // 根据级别设置建议
        self.suggested_action = match self.level {
            TokenWarningLevel::Warning => Some(TokenWarningAction::Compact),
            TokenWarningLevel::Critical => Some(if self.auto_compact_enabled {
                TokenWarningAction::Cleanup
            } else {
                TokenWarningAction::Compact
            }),
            TokenWarningLevel::Emergency => Some(TokenWarningAction::NewConversation),
            _ => None,
        };
    }

    /// 使用百分比。
    pub fn usage_percentage(&self) -> f64 {
        if self.max_tokens == 0 {
            0.0
        } else {
            (self.current_tokens as f64 / self.max_tokens as f64) * 100.0
        }
    }

    /// 是否应该显示警告。
    pub fn should_show(&self) -> bool {
        !self.suppressed && self.level as u8 >= TokenWarningLevel::Notice as u8
    }

    /// 抑制警告。
    pub fn suppress(&mut self) {
        self.suppressed = true;
    }

    /// 渲染警告。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染警告。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.should_show() {
            return UiNode::EmptyLine;
        }

        let catalog = I18nCatalog::builtin();

        let mut rows = Vec::new();

        // 警告行
        rows.push(UiNode::row(vec![
            UiNode::styled_text(format!("{} ", self.level.icon()), self.level.style()),
            UiNode::styled_text(self.level.message_for_locale(locale), self.level.style()),
            UiNode::styled_text(
                format!(
                    " ({})",
                    catalog.t_with_params(
                        locale,
                        "tokenWarning.usage",
                        &[
                            ("percentage", &format!("{:.0}", self.usage_percentage())),
                            ("current", &Self::format_tokens(self.current_tokens)),
                            ("max", &Self::format_tokens(self.max_tokens)),
                        ],
                    ),
                ),
                TextStyle::dim(),
            ),
        ]));

        // 升级建议
        if let Some(ref msg) = self.upgrade_message {
            rows.push(UiNode::styled_text(
                format!("  💡 {}", msg),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        // 建议操作
        if let Some(ref action) = self.suggested_action {
            rows.push(UiNode::styled_text(
                format!("  → {}", action.label_for_locale(locale)),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        UiNode::column(rows)
    }

    /// 格式化 token 数量。
    fn format_tokens(tokens: u64) -> String {
        if tokens >= 1_000_000 {
            format!("{:.1}M", tokens as f64 / 1_000_000.0)
        } else if tokens >= 1_000 {
            format!("{:.1}K", tokens as f64 / 1_000.0)
        } else {
            format!("{}", tokens)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_warning_level_from_percentage() {
        assert_eq!(
            TokenWarningLevel::from_percentage(30.0),
            TokenWarningLevel::Normal
        );
        assert_eq!(
            TokenWarningLevel::from_percentage(60.0),
            TokenWarningLevel::Notice
        );
        assert_eq!(
            TokenWarningLevel::from_percentage(75.0),
            TokenWarningLevel::Warning
        );
        assert_eq!(
            TokenWarningLevel::from_percentage(90.0),
            TokenWarningLevel::Critical
        );
        assert_eq!(
            TokenWarningLevel::from_percentage(97.0),
            TokenWarningLevel::Emergency
        );
    }

    #[test]
    fn token_warning_state_new() {
        let state = TokenWarningState::new("gpt-4", 128_000);
        assert_eq!(state.model, "gpt-4");
        assert_eq!(state.level, TokenWarningLevel::Normal);
    }

    #[test]
    fn token_warning_update() {
        let mut state = TokenWarningState::new("gpt-4", 100_000);
        state.update(75_000);
        assert_eq!(state.level, TokenWarningLevel::Warning);
        assert!(state.suggested_action.is_some());
    }

    #[test]
    fn token_warning_should_show() {
        let mut state = TokenWarningState::new("gpt-4", 100_000);
        state.update(30_000);
        assert!(!state.should_show());

        state.update(60_000);
        assert!(state.should_show());
    }

    #[test]
    fn token_warning_suppress() {
        let mut state = TokenWarningState::new("gpt-4", 100_000);
        state.update(90_000);
        assert!(state.should_show());
        state.suppress();
        assert!(!state.should_show());
    }

    #[test]
    fn token_warning_render_normal() {
        let mut state = TokenWarningState::new("gpt-4", 100_000);
        state.update(30_000);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.trim().is_empty());
    }

    #[test]
    fn token_warning_render_warning() {
        let mut state = TokenWarningState::new("gpt-4", 100_000);
        state.update(80_000);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("high"));
        assert!(output.contains("80%"));
    }

    #[test]
    fn token_warning_action_label() {
        assert_eq!(
            TokenWarningAction::Compact.label_for_locale(Locale::En),
            "Compact conversation"
        );
        assert_eq!(
            TokenWarningAction::NewConversation.label_for_locale(Locale::En),
            "Start new conversation"
        );
        assert_eq!(
            TokenWarningAction::Compact.label_for_locale(Locale::Zh),
            "压缩对话"
        );
    }

    #[test]
    fn token_warning_render_uses_chinese_locale() {
        let mut state = TokenWarningState::new("gpt-4", 100_000);
        state.update(90_000);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(output.contains("上下文使用量很高"));
        assert!(output.contains("90%"));
        assert!(output.contains("压缩对话"));
    }
}
