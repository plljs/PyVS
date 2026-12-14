//! 统计面板。
//!
//! 提供会话统计信息的可视化展示。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 统计数据。
#[derive(Debug, Clone, PartialEq)]
pub struct SessionStats {
    /// 总消息数。
    pub total_messages: usize,
    /// 用户消息数。
    pub user_messages: usize,
    /// 助手消息数。
    pub assistant_messages: usize,
    /// 总 token 数。
    pub total_tokens: u64,
    /// 输入 token 数。
    pub input_tokens: u64,
    /// 输出 token 数。
    pub output_tokens: u64,
    /// 缓存 token 数。
    pub cached_tokens: u64,
    /// 总成本（美元）。
    pub total_cost: f64,
    /// 工具调用次数。
    pub tool_calls: usize,
    /// 会话时长（秒）。
    pub duration_secs: u64,
    /// 模型名称。
    pub model: String,
}

impl SessionStats {
    /// 创建空统计。
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            total_messages: 0,
            user_messages: 0,
            assistant_messages: 0,
            total_tokens: 0,
            input_tokens: 0,
            output_tokens: 0,
            cached_tokens: 0,
            total_cost: 0.0,
            tool_calls: 0,
            duration_secs: 0,
            model: model.into(),
        }
    }

    /// 格式化时长。
    fn format_duration(secs: u64) -> String {
        if secs < 60 {
            format!("{}s", secs)
        } else if secs < 3600 {
            format!("{}m {}s", secs / 60, secs % 60)
        } else {
            format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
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
}

/// 统计面板状态。
#[derive(Debug, Clone, PartialEq)]
pub struct StatsPanelState {
    /// 统计数据。
    pub stats: SessionStats,
    /// 是否展开详情。
    pub expanded: bool,
}

impl StatsPanelState {
    /// 创建统计面板。
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            stats: SessionStats::new(model),
            expanded: false,
        }
    }

    /// 切换展开。
    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    pub fn render_summary(&self) -> UiNode {
        self.render_summary_for_locale(get_language())
    }

    /// 按指定语言渲染摘要行。
    pub fn render_summary_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let messages = self.stats.total_messages.to_string();
        let tokens = SessionStats::format_tokens(self.stats.total_tokens);
        let cost = format!("${:.2}", self.stats.total_cost);
        UiNode::row(vec![
            UiNode::styled_text(
                catalog.t_with_params(locale, "tui.stats.messages", &[("count", &messages)]),
                TextStyle::dim(),
            ),
            UiNode::styled_text(" | ", TextStyle::dim()),
            UiNode::styled_text(tokens, TextStyle::default()),
            UiNode::styled_text(catalog.t(locale, "tui.stats.tokens"), TextStyle::dim()),
            UiNode::styled_text(" | ", TextStyle::dim()),
            UiNode::styled_text(cost, TextStyle::color(TuiColor::Warning)),
        ])
    }

    /// 渲染详情面板。
    pub fn render_detail(&self) -> UiNode {
        self.render_detail_for_locale(get_language())
    }

    /// 按指定语言渲染详情面板。
    pub fn render_detail_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.stats.title"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.stats.messagesHeading"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::row(vec![
            UiNode::styled_text(catalog.t(locale, "tui.stats.total"), TextStyle::default()),
            UiNode::text(self.stats.total_messages.to_string()),
        ]));
        rows.push(UiNode::row(vec![
            UiNode::styled_text(catalog.t(locale, "tui.stats.user"), TextStyle::default()),
            UiNode::styled_text(
                self.stats.user_messages.to_string(),
                TextStyle::color(TuiColor::AnsiCyan),
            ),
        ]));
        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.stats.assistant"),
                TextStyle::default(),
            ),
            UiNode::styled_text(
                self.stats.assistant_messages.to_string(),
                TextStyle::color(TuiColor::AnsiBlue),
            ),
        ]));
        rows.push(UiNode::EmptyLine);

        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.stats.tokensHeading"),
            TextStyle::bold(),
        ));
        for (key, value, style) in [
            (
                "tui.stats.total",
                SessionStats::format_tokens(self.stats.total_tokens),
                TextStyle::default(),
            ),
            (
                "tui.stats.input",
                SessionStats::format_tokens(self.stats.input_tokens),
                TextStyle::default(),
            ),
            (
                "tui.stats.output",
                SessionStats::format_tokens(self.stats.output_tokens),
                TextStyle::default(),
            ),
        ] {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(catalog.t(locale, key), TextStyle::default()),
                UiNode::styled_text(value, style),
            ]));
        }
        if self.stats.cached_tokens > 0 {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(catalog.t(locale, "tui.stats.cached"), TextStyle::default()),
                UiNode::styled_text(
                    SessionStats::format_tokens(self.stats.cached_tokens),
                    TextStyle::color(TuiColor::Success),
                ),
            ]));
        }
        rows.push(UiNode::EmptyLine);

        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.stats.toolCalls"),
                TextStyle::default(),
            ),
            UiNode::text(self.stats.tool_calls.to_string()),
        ]));
        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.stats.duration"),
                TextStyle::default(),
            ),
            UiNode::text(SessionStats::format_duration(self.stats.duration_secs)),
        ]));
        rows.push(UiNode::row(vec![
            UiNode::styled_text(catalog.t(locale, "tui.stats.cost"), TextStyle::default()),
            UiNode::styled_text(
                format!("${:.4}", self.stats.total_cost),
                TextStyle::color(TuiColor::Warning),
            ),
        ]));
        rows.push(UiNode::row(vec![
            UiNode::styled_text(catalog.t(locale, "tui.stats.model"), TextStyle::default()),
            UiNode::styled_text(&self.stats.model, TextStyle::dim()),
        ]));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_stats_new() {
        let stats = SessionStats::new("gpt-4");
        assert_eq!(stats.model, "gpt-4");
        assert_eq!(stats.total_messages, 0);
    }

    #[test]
    fn stats_panel_new() {
        let panel = StatsPanelState::new("claude-sonnet");
        assert!(!panel.expanded);
        assert_eq!(panel.stats.total_messages, 0);
    }

    #[test]
    fn stats_panel_toggle() {
        let mut panel = StatsPanelState::new("test");
        assert!(!panel.expanded);
        panel.toggle();
        assert!(panel.expanded);
    }

    #[test]
    fn format_duration_test() {
        assert_eq!(SessionStats::format_duration(30), "30s");
        assert_eq!(SessionStats::format_duration(90), "1m 30s");
        assert_eq!(SessionStats::format_duration(3661), "1h 1m");
    }

    #[test]
    fn format_tokens_test() {
        assert_eq!(SessionStats::format_tokens(500), "500");
        assert_eq!(SessionStats::format_tokens(5000), "5.0K");
        assert_eq!(SessionStats::format_tokens(1_500_000), "1.5M");
    }

    #[test]
    fn stats_render_summary() {
        let mut panel = StatsPanelState::new("test");
        panel.stats.total_messages = 10;
        panel.stats.total_tokens = 50_000;
        panel.stats.total_cost = 1.25;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&panel.render_summary_for_locale(Locale::En));
        assert!(output.contains("10 msgs"));
        assert!(output.contains("$1.25"));
    }

    #[test]
    fn stats_render_detail() {
        let mut panel = StatsPanelState::new("gpt-4");
        panel.stats.total_messages = 20;
        panel.stats.user_messages = 10;
        panel.stats.assistant_messages = 10;
        panel.stats.total_tokens = 100_000;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 30).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&panel.render_detail_for_locale(Locale::En));
        assert!(output.contains("Session Statistics"));
        assert!(output.contains("20"));
        assert!(output.contains("gpt-4"));
    }
}
