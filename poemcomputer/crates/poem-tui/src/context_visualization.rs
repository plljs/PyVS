//! 上下文可视化组件。
//!
//! 提供详细的 token 使用分类、上下文建议等功能。

use crate::{TextStyle, TuiColor, UiNode};

/// Token 使用分类。
#[derive(Debug, Clone, PartialEq)]
pub struct TokenCategory {
    /// 分类名称。
    pub name: String,
    /// Token 数量。
    pub tokens: u64,
    /// 占总量百分比。
    pub percentage: f64,
    /// 分类颜色。
    pub color: TuiColor,
}

impl TokenCategory {
    /// 创建分类。
    pub fn new(name: impl Into<String>, tokens: u64, total: u64, color: TuiColor) -> Self {
        let percentage = if total > 0 {
            (tokens as f64 / total as f64) * 100.0
        } else {
            0.0
        };
        Self {
            name: name.into(),
            tokens,
            percentage,
            color,
        }
    }
}

/// 上下文建议。
#[derive(Debug, Clone, PartialEq)]
pub struct ContextSuggestion {
    /// 建议类型。
    pub suggestion_type: ContextSuggestionType,
    /// 建议内容。
    pub message: String,
    /// 可节省的 token 数。
    pub potential_savings: Option<u64>,
}

/// 建议类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextSuggestionType {
    /// 压缩对话。
    Compact,
    /// 清理上下文。
    Cleanup,
    /// 升级模型。
    Upgrade,
    /// 优化提示。
    Optimize,
}

impl ContextSuggestionType {
    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            ContextSuggestionType::Compact => "📦",
            ContextSuggestionType::Cleanup => "🧹",
            ContextSuggestionType::Upgrade => "⬆️",
            ContextSuggestionType::Optimize => "💡",
        }
    }

    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            ContextSuggestionType::Compact => "Compact",
            ContextSuggestionType::Cleanup => "Cleanup",
            ContextSuggestionType::Upgrade => "Upgrade",
            ContextSuggestionType::Optimize => "Optimize",
        }
    }
}

/// 上下文可视化状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ContextVisualizationState {
    /// 总 token 数。
    pub total_tokens: u64,
    /// 最大 token 数。
    pub max_tokens: u64,
    /// 使用分类。
    pub categories: Vec<TokenCategory>,
    /// 建议列表。
    pub suggestions: Vec<ContextSuggestion>,
    /// 模型名称。
    pub model: String,
    /// 是否展开详情。
    pub expanded: bool,
    /// 自动压缩是否启用。
    pub auto_compact_enabled: bool,
    /// 已压缩的消息数。
    pub compacted_messages: usize,
}

impl ContextVisualizationState {
    /// 创建上下文可视化。
    pub fn new(model: impl Into<String>, max_tokens: u64) -> Self {
        Self {
            total_tokens: 0,
            max_tokens,
            categories: Vec::new(),
            suggestions: Vec::new(),
            model: model.into(),
            expanded: false,
            auto_compact_enabled: false,
            compacted_messages: 0,
        }
    }

    /// 设置自动压缩状态。
    pub fn with_auto_compact(mut self, enabled: bool, compacted: usize) -> Self {
        self.auto_compact_enabled = enabled;
        self.compacted_messages = compacted;
        self
    }

    /// 更新 token 使用。
    pub fn update(&mut self, total: u64, categories: Vec<TokenCategory>) {
        self.total_tokens = total;
        self.categories = categories;
    }

    /// 添加建议。
    pub fn add_suggestion(&mut self, suggestion: ContextSuggestion) {
        self.suggestions.push(suggestion);
    }

    /// 使用百分比。
    pub fn usage_percentage(&self) -> f64 {
        if self.max_tokens == 0 {
            0.0
        } else {
            (self.total_tokens as f64 / self.max_tokens as f64) * 100.0
        }
    }

    /// 是否接近限制。
    pub fn is_near_limit(&self) -> bool {
        self.usage_percentage() > 80.0
    }

    /// 切换展开。
    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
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

    /// 渲染上下文摘要行。
    pub fn render_summary(&self) -> UiNode {
        let percentage = self.usage_percentage();
        let style = if percentage > 80.0 {
            TextStyle::color(TuiColor::Error)
        } else if percentage > 50.0 {
            TextStyle::color(TuiColor::Warning)
        } else {
            TextStyle::color(TuiColor::Success)
        };

        let bar_width = 20;
        let filled = ((percentage / 100.0) * bar_width as f64) as usize;
        let empty = bar_width - filled;
        let bar: String = "█".repeat(filled) + &"░".repeat(empty);

        UiNode::row(vec![
            UiNode::styled_text(format!("{} ", self.model), TextStyle::dim()),
            UiNode::styled_text(bar, style),
            UiNode::styled_text(
                format!(
                    " {:.0}% ({}/{})",
                    percentage,
                    Self::format_tokens(self.total_tokens),
                    Self::format_tokens(self.max_tokens)
                ),
                TextStyle::default(),
            ),
        ])
    }

    /// 渲染详细分类。
    pub fn render_detail(&self) -> UiNode {
        let mut rows = Vec::new();

        // 标题
        rows.push(UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.6e59a3005d87"), TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!(
                    "{}/{} ({:.0}%)",
                    Self::format_tokens(self.total_tokens),
                    Self::format_tokens(self.max_tokens),
                    self.usage_percentage()
                ),
                TextStyle::dim(),
            ),
        ]));
        rows.push(UiNode::EmptyLine);

        // 分类条形图
        if !self.categories.is_empty() {
            let max_tokens = self.categories.iter().map(|c| c.tokens).max().unwrap_or(1);

            for category in &self.categories {
                let bar_width = 30;
                let filled = if max_tokens > 0 {
                    ((category.tokens as f64 / max_tokens as f64) * bar_width as f64) as usize
                } else {
                    0
                };
                let bar: String = "█".repeat(filled) + &"░".repeat(bar_width - filled);

                rows.push(UiNode::row(vec![
                    UiNode::styled_text(format!("{:<20}", category.name), TextStyle::default()),
                    UiNode::styled_text(bar, TextStyle::color(category.color)),
                    UiNode::styled_text(
                        format!(
                            " {} ({:.0}%)",
                            Self::format_tokens(category.tokens),
                            category.percentage
                        ),
                        TextStyle::dim(),
                    ),
                ]));
            }

            rows.push(UiNode::EmptyLine);
        }

        // 自动压缩状态
        if self.auto_compact_enabled {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("tui.text.050b305e96f2"), TextStyle::dim()),
                UiNode::styled_text(
                    poem_i18n::t("tui.thinking.enabledShort"),
                    TextStyle::color(TuiColor::Success),
                ),
                if self.compacted_messages > 0 {
                    UiNode::styled_text(
                        poem_i18n::t_with_params(
                            "tui.text.bcd5d4a35af5",
                            &[("p0", &format!("{}", self.compacted_messages))],
                        ),
                        TextStyle::dim(),
                    )
                } else {
                    UiNode::text("")
                },
            ]));
            rows.push(UiNode::EmptyLine);
        }

        // 建议
        if !self.suggestions.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.407fab696b71"),
                TextStyle::bold(),
            ));
            for suggestion in &self.suggestions {
                let mut parts = vec![
                    UiNode::styled_text(
                        format!("{} ", suggestion.suggestion_type.icon()),
                        TextStyle::default(),
                    ),
                    UiNode::styled_text(&suggestion.message, TextStyle::default()),
                ];

                if let Some(savings) = suggestion.potential_savings {
                    parts.push(UiNode::styled_text(
                        poem_i18n::t_with_params(
                            "tui.text.2a0bc024212f",
                            &[("p0", &format!("{}", Self::format_tokens(savings)))],
                        ),
                        TextStyle::color(TuiColor::Success),
                    ));
                }

                rows.push(UiNode::row(parts));
            }
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state() -> ContextVisualizationState {
        let mut state = ContextVisualizationState::new("claude-sonnet", 200_000);
        state.update(
            120_000,
            vec![
                TokenCategory::new("System Prompt", 20_000, 120_000, TuiColor::AnsiCyan),
                TokenCategory::new("Messages", 60_000, 120_000, TuiColor::AnsiBlue),
                TokenCategory::new("Tool Results", 30_000, 120_000, TuiColor::AnsiMagenta),
                TokenCategory::new("Cache", 10_000, 120_000, TuiColor::Success),
            ],
        );
        state.add_suggestion(ContextSuggestion {
            suggestion_type: ContextSuggestionType::Compact,
            message: "Consider compacting old messages".to_string(),
            potential_savings: Some(30_000),
        });
        state
    }

    #[test]
    fn token_category_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let cat = TokenCategory::new("Test", 500, 1000, TuiColor::AnsiCyan);
        assert_eq!(cat.name, "Test");
        assert_eq!(cat.tokens, 500);
        assert!((cat.percentage - 50.0).abs() < 0.01);
    }

    #[test]
    fn context_suggestion_type_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(ContextSuggestionType::Compact.label(), "Compact");
        assert!(!ContextSuggestionType::Upgrade.icon().is_empty());
    }

    #[test]
    fn context_viz_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ContextVisualizationState::new("gpt-4", 128_000);
        assert_eq!(state.model, "gpt-4");
        assert_eq!(state.max_tokens, 128_000);
        assert_eq!(state.total_tokens, 0);
    }

    #[test]
    fn context_viz_usage() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = sample_state();
        assert!((state.usage_percentage() - 60.0).abs() < 0.01);
        assert!(!state.is_near_limit());
    }

    #[test]
    fn context_viz_near_limit() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ContextVisualizationState::new("test", 100_000);
        state.total_tokens = 85_000;
        assert!(state.is_near_limit());
    }

    #[test]
    fn context_viz_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = ContextVisualizationState::new("test", 100_000);
        assert!(!state.expanded);
        state.toggle();
        assert!(state.expanded);
    }

    #[test]
    fn context_viz_render_summary() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = sample_state();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_summary());
        assert!(output.contains("claude-sonnet"));
        assert!(output.contains("60%"));
    }

    #[test]
    fn context_viz_render_detail() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = sample_state();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 25).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_detail());
        assert!(output.contains("Context Usage"));
        assert!(output.contains("System Prompt"));
        assert!(output.contains("Messages"));
        assert!(output.contains("Suggestions"));
    }
}
