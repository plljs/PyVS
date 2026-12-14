//! 压缩摘要组件。
//!
//! 提供对话压缩后的摘要显示。

use crate::{TextStyle, TuiColor, UiNode};

/// 压缩摘要状态。
#[derive(Debug, Clone, PartialEq)]
pub struct CompactSummaryState {
    /// 原始消息数。
    pub original_count: usize,
    /// 压缩后 token 数。
    pub compacted_tokens: u64,
    /// 原始 token 数。
    pub original_tokens: u64,
    /// 节省的 token 数。
    pub saved_tokens: u64,
    /// 压缩时间。
    pub timestamp: String,
    /// 摘要文本。
    pub summary: String,
    /// 是否展开。
    pub expanded: bool,
}

impl CompactSummaryState {
    /// 创建压缩摘要。
    pub fn new(
        original_count: usize,
        original_tokens: u64,
        compacted_tokens: u64,
        summary: impl Into<String>,
    ) -> Self {
        Self {
            original_count,
            compacted_tokens,
            original_tokens,
            saved_tokens: original_tokens.saturating_sub(compacted_tokens),
            timestamp: String::new(),
            summary: summary.into(),
            expanded: false,
        }
    }

    /// 设置时间戳。
    pub fn with_timestamp(mut self, ts: impl Into<String>) -> Self {
        self.timestamp = ts.into();
        self
    }

    /// 切换展开。
    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    /// 节省百分比。
    pub fn savings_percentage(&self) -> f64 {
        if self.original_tokens == 0 {
            0.0
        } else {
            (self.saved_tokens as f64 / self.original_tokens as f64) * 100.0
        }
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

    /// 渲染压缩摘要。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        // 摘要行
        let toggle = if self.expanded { "▼" } else { "▶" };
        rows.push(UiNode::row(vec![
            UiNode::styled_text(format!("{} ", toggle), TextStyle::dim()),
            UiNode::styled_text(
                poem_i18n::t("tui.compact.conversationCompacted"),
                TextStyle::color(TuiColor::Suggestion),
            ),
            UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.32bc15846cf7",
                    &[
                        ("p0", &format!("{}", self.original_count)),
                        (
                            "p1",
                            &format!("{}", Self::format_tokens(self.original_tokens)),
                        ),
                        (
                            "p2",
                            &format!("{}", Self::format_tokens(self.compacted_tokens)),
                        ),
                        ("p3", &format!("{:.0}", self.savings_percentage())),
                    ],
                ),
                TextStyle::dim(),
            ),
        ]));

        // 展开的摘要
        if self.expanded {
            rows.push(UiNode::EmptyLine);
            for line in self.summary.lines() {
                rows.push(UiNode::styled_text(
                    format!("  {}", line),
                    TextStyle::default(),
                ));
            }
            if !self.timestamp.is_empty() {
                rows.push(UiNode::EmptyLine);
                rows.push(UiNode::styled_text(
                    poem_i18n::t_with_params(
                        "tui.text.d8b0a39e8a59",
                        &[("p0", &format!("{}", self.timestamp))],
                    ),
                    TextStyle::dim(),
                ));
            }
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_summary_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = CompactSummaryState::new(20, 50_000, 10_000, "Summary of conversation");
        assert_eq!(state.original_count, 20);
        assert_eq!(state.saved_tokens, 40_000);
    }

    #[test]
    fn compact_summary_savings() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = CompactSummaryState::new(10, 100_000, 25_000, "Summary");
        assert!((state.savings_percentage() - 75.0).abs() < 0.01);
    }

    #[test]
    fn compact_summary_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CompactSummaryState::new(5, 10_000, 5_000, "Summary");
        assert!(!state.expanded);
        state.toggle();
        assert!(state.expanded);
    }

    #[test]
    fn compact_summary_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = CompactSummaryState::new(20, 50_000, 10_000, "Key points discussed");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("compacted"));
        assert!(output.contains("20 msgs"));
    }

    #[test]
    fn compact_summary_render_expanded() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state =
            CompactSummaryState::new(10, 50_000, 10_000, "Line 1\nLine 2").with_timestamp("10:30");
        let mut state = state;
        state.toggle();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Line 1"));
        assert!(output.contains("Line 2"));
        assert!(output.contains("10:30"));
    }
}
