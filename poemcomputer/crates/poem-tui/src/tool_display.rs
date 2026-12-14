//! 工具调用显示增强。
//!
//! 提供分组工具调用、折叠长输出、执行时间显示等功能。

use crate::text_width::truncate_display_width;
use crate::{TextStyle, TuiColor, UiNode};

const TOOL_PARAM_MAX_WIDTH: usize = 60;
const TOOL_DETAIL_PREVIEW_LINES: usize = 6;

/// 工具调用状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolCallStatus {
    /// 等待中。
    Pending,
    /// 运行中。
    Running,
    /// 成功完成。
    Success,
    /// 失败。
    Failed,
    /// 已取消。
    Cancelled,
    /// 被拒绝。
    Rejected,
}

impl ToolCallStatus {
    pub fn icon(self) -> &'static str {
        match self {
            ToolCallStatus::Pending => "○",
            ToolCallStatus::Running => "◐",
            ToolCallStatus::Success => "✓",
            ToolCallStatus::Failed => "✗",
            ToolCallStatus::Cancelled => "◌",
            ToolCallStatus::Rejected => "⊘",
        }
    }

    pub fn style(self) -> TextStyle {
        match self {
            ToolCallStatus::Pending => TextStyle::color(TuiColor::Dim),
            ToolCallStatus::Running => TextStyle::color(TuiColor::Suggestion),
            ToolCallStatus::Success => TextStyle::color(TuiColor::Success),
            ToolCallStatus::Failed => TextStyle::color(TuiColor::Error),
            ToolCallStatus::Cancelled => TextStyle::color(TuiColor::Warning),
            ToolCallStatus::Rejected => TextStyle::color(TuiColor::Error),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ToolCallStatus::Pending => "pending",
            ToolCallStatus::Running => "running",
            ToolCallStatus::Success => "done",
            ToolCallStatus::Failed => "failed",
            ToolCallStatus::Cancelled => "cancelled",
            ToolCallStatus::Rejected => "rejected",
        }
    }
}

/// 单个工具调用。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// 工具名称。
    pub name: String,
    /// 工具 ID。
    pub id: String,
    /// 状态。
    pub status: ToolCallStatus,
    /// 参数摘要。
    pub params_summary: Option<String>,
    /// 结果摘要。
    pub result_summary: Option<String>,
    /// 执行时间（毫秒）。
    pub duration_ms: Option<u64>,
    /// 输出行数。
    pub output_lines: Option<usize>,
    /// 是否展开显示。
    pub expanded: bool,
}

impl ToolCall {
    /// 创建工具调用。
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            id: id.into(),
            status: ToolCallStatus::Pending,
            params_summary: None,
            result_summary: None,
            duration_ms: None,
            output_lines: None,
            expanded: false,
        }
    }

    /// 设置状态。
    pub fn with_status(mut self, status: ToolCallStatus) -> Self {
        self.status = status;
        self
    }

    /// 设置参数摘要。
    pub fn with_params(mut self, params: impl Into<String>) -> Self {
        self.params_summary = Some(params.into());
        self
    }

    /// 设置结果摘要。
    pub fn with_result(mut self, result: impl Into<String>) -> Self {
        self.result_summary = Some(result.into());
        self
    }

    /// 设置执行时间。
    pub fn with_duration(mut self, ms: u64) -> Self {
        self.duration_ms = Some(ms);
        self
    }

    /// 设置输出行数。
    pub fn with_output_lines(mut self, lines: usize) -> Self {
        self.output_lines = Some(lines);
        self
    }

    /// 格式化执行时间。
    pub fn format_duration(&self) -> String {
        match self.duration_ms {
            Some(ms) if ms < 1000 => format!("{}ms", ms),
            Some(ms) if ms < 60000 => format!("{:.1}s", ms as f64 / 1000.0),
            Some(ms) => format!("{}m{}s", ms / 60000, (ms % 60000) / 1000),
            None => String::new(),
        }
    }

    /// 渲染单行摘要。
    pub fn render_summary(&self) -> UiNode {
        let mut parts = vec![
            UiNode::styled_text(format!("{} ", self.status.icon()), self.status.style()),
            UiNode::styled_text(&self.name, TextStyle::bold()),
        ];

        // 参数摘要
        if let Some(params) = &self.params_summary {
            let display = format!("({})", truncate_with_ellipsis(params, TOOL_PARAM_MAX_WIDTH));
            parts.push(UiNode::styled_text(display, TextStyle::dim()));
        }

        // 执行时间
        let duration = self.format_duration();
        if !duration.is_empty() {
            parts.push(UiNode::styled_text(
                format!(" {}", duration),
                TextStyle::color(TuiColor::Dim),
            ));
        }

        // 输出行数
        if let Some(lines) = self.output_lines {
            parts.push(UiNode::styled_text(
                format!(" ({} lines)", lines),
                TextStyle::dim(),
            ));
        }

        UiNode::row(parts)
    }

    /// 渲染详情（展开时）。
    pub fn render_detail(&self) -> UiNode {
        let mut rows = vec![self.render_summary()];

        if self.expanded {
            if let Some(params) = &self.params_summary {
                rows.extend(render_preview_block("params", params, TextStyle::dim()));
            }
            if let Some(result) = &self.result_summary {
                rows.extend(render_preview_block("result", result, TextStyle::dim()));
            }
        }

        UiNode::column(rows)
    }
}

fn truncate_with_ellipsis(text: &str, max_width: usize) -> String {
    if crate::text_width::text_display_width(text) <= max_width {
        return text.to_string();
    }
    let truncated = truncate_display_width(text, max_width.saturating_sub(1));
    format!("{truncated}…")
}

fn render_preview_block(label: &str, content: &str, label_style: TextStyle) -> Vec<UiNode> {
    let lines: Vec<&str> = content.lines().collect();
    let hidden = lines.len().saturating_sub(TOOL_DETAIL_PREVIEW_LINES);
    let mut rows = Vec::new();
    rows.push(UiNode::styled_text(format!("  {label}:"), label_style));
    for line in lines.iter().take(TOOL_DETAIL_PREVIEW_LINES) {
        rows.push(UiNode::row(vec![
            UiNode::styled_text("    ", TextStyle::dim()),
            UiNode::styled_text(*line, terminal_line_style(line)),
        ]));
    }
    if lines.is_empty() {
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.4fdde9572ed1"),
            TextStyle::dim(),
        ));
    }
    if hidden > 0 {
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params("tui.text.2649a11899d1", &[("p0", &format!("{hidden}"))]),
            TextStyle::dim(),
        ));
    }
    rows
}

fn terminal_line_style(line: &str) -> TextStyle {
    let lower = line.to_ascii_lowercase();
    if line.starts_with('+') && !line.starts_with("+++") {
        TextStyle::color(TuiColor::Success)
    } else if line.starts_with('-') && !line.starts_with("---") {
        TextStyle::color(TuiColor::Error)
    } else if line.starts_with("@@") || line.starts_with("+++") || line.starts_with("---") {
        TextStyle::color(TuiColor::AnsiCyan)
    } else if lower.contains("error") || lower.contains("failed") || lower.contains("fatal") {
        TextStyle::color(TuiColor::Error)
    } else if lower.contains("warning") || lower.contains("warn") {
        TextStyle::color(TuiColor::Warning)
    } else if lower.contains("success") || lower.contains("passed") || lower.contains("ok") {
        TextStyle::color(TuiColor::Success)
    } else {
        TextStyle::dim()
    }
}

/// 分组工具调用。
///
/// 将连续的工具调用分组显示，支持折叠/展开。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GroupedToolCalls {
    /// 组内工具调用。
    pub calls: Vec<ToolCall>,
    /// 组标题。
    pub title: Option<String>,
    /// 是否折叠。
    pub collapsed: bool,
}

impl GroupedToolCalls {
    /// 创建空分组。
    pub fn new() -> Self {
        Self {
            calls: Vec::new(),
            title: None,
            collapsed: false,
        }
    }

    /// 设置标题。
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// 添加工具调用。
    pub fn push(&mut self, call: ToolCall) {
        self.calls.push(call);
    }

    /// 切换折叠状态。
    pub fn toggle(&mut self) {
        self.collapsed = !self.collapsed;
    }

    /// 完成的调用数。
    pub fn completed_count(&self) -> usize {
        self.calls.iter().filter(|c| c.status.is_terminal()).count()
    }

    /// 总调用数。
    pub fn total_count(&self) -> usize {
        self.calls.len()
    }

    /// 是否全部完成。
    pub fn all_done(&self) -> bool {
        self.calls.iter().all(|c| c.status.is_terminal())
    }

    /// 渲染分组。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        // 组标题
        let title = self
            .title
            .clone()
            .unwrap_or_else(|| poem_i18n::t("ui.text.a8ca3c13eb75"));
        let toggle = if self.collapsed { "▶" } else { "▼" };
        let summary = format!(
            "{} {} ({}/{})",
            toggle,
            title,
            self.completed_count(),
            self.total_count(),
        );
        rows.push(UiNode::styled_text(summary, TextStyle::bold()));

        // 调用列表
        if !self.collapsed {
            for call in &self.calls {
                rows.push(call.render_detail());
            }
        }

        UiNode::column(rows)
    }
}

/// 折叠的长内容。
///
/// 用于折叠长读取/搜索结果。
#[derive(Debug, Clone, PartialEq)]
pub struct CollapsedContent {
    /// 内容类型标签。
    pub content_type: String,
    /// 原始行数。
    pub total_lines: usize,
    /// 折叠后显示的行数。
    pub show_lines: usize,
    /// 内容文本。
    pub content: String,
    /// 是否展开。
    pub expanded: bool,
}

impl CollapsedContent {
    /// 创建折叠内容。
    pub fn new(content_type: impl Into<String>, content: impl Into<String>) -> Self {
        let content_str = content.into();
        let total_lines = content_str.lines().count();
        Self {
            content_type: content_type.into(),
            total_lines,
            show_lines: 5,
            content: content_str,
            expanded: false,
        }
    }

    /// 设置显示行数。
    pub fn with_show_lines(mut self, lines: usize) -> Self {
        self.show_lines = lines;
        self
    }

    /// 切换展开状态。
    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    /// 渲染折叠内容。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        let hidden = self.total_lines.saturating_sub(self.show_lines);
        let toggle = if self.expanded { "▼" } else { "▶" };

        rows.push(UiNode::styled_text(
            format!(
                "{} {} ({} lines, {} hidden)",
                toggle, self.content_type, self.total_lines, hidden,
            ),
            TextStyle::dim(),
        ));

        let lines: Vec<&str> = self.content.lines().collect();
        let display_lines = if self.expanded {
            lines.len()
        } else {
            self.show_lines.min(lines.len())
        };

        for line in lines.iter().take(display_lines) {
            rows.push(UiNode::text(line.to_string()));
        }

        if !self.expanded && hidden > 0 {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.b6f6a8c874cf",
                    &[("p0", &format!("{}", hidden))],
                ),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        UiNode::column(rows)
    }
}

/// 工具执行进度指示器。
#[derive(Debug, Clone, PartialEq)]
pub struct ToolProgressIndicator {
    /// 当前工具名。
    pub tool_name: String,
    /// 进度消息。
    pub message: String,
    /// 已用时间（毫秒）。
    pub elapsed_ms: u64,
    /// 动画帧索引。
    pub frame: usize,
}

impl ToolProgressIndicator {
    /// 创建进度指示器。
    pub fn new(tool_name: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            message: String::new(),
            elapsed_ms: 0,
            frame: 0,
        }
    }

    /// 更新消息。
    pub fn with_message(mut self, msg: impl Into<String>) -> Self {
        self.message = msg.into();
        self
    }

    /// 动画帧。
    pub fn tick(&mut self) {
        self.frame = (self.frame + 1) % 4;
    }

    /// 渲染进度行。
    pub fn render(&self) -> UiNode {
        let spinner = match self.frame % 4 {
            0 => "◐",
            1 => "◓",
            2 => "◑",
            3 => "◒",
            _ => "◐",
        };

        let elapsed = if self.elapsed_ms < 1000 {
            format!("{}ms", self.elapsed_ms)
        } else {
            format!("{:.1}s", self.elapsed_ms as f64 / 1000.0)
        };

        UiNode::row(vec![
            UiNode::styled_text(
                format!("{} ", spinner),
                TextStyle::color(TuiColor::Suggestion),
            ),
            UiNode::styled_text(&self.tool_name, TextStyle::bold()),
            UiNode::text(" "),
            UiNode::styled_text(&self.message, TextStyle::dim()),
            UiNode::styled_text(format!(" ({})", elapsed), TextStyle::dim()),
        ])
    }
}

impl ToolCallStatus {
    fn is_terminal(self) -> bool {
        matches!(
            self,
            ToolCallStatus::Success
                | ToolCallStatus::Failed
                | ToolCallStatus::Cancelled
                | ToolCallStatus::Rejected
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_call_status_icons() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(ToolCallStatus::Success.icon(), "✓");
        assert_eq!(ToolCallStatus::Failed.icon(), "✗");
        assert_eq!(ToolCallStatus::Running.icon(), "◐");
    }

    #[test]
    fn tool_call_status_labels() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(ToolCallStatus::Success.label(), "done");
        assert_eq!(ToolCallStatus::Running.label(), "running");
    }

    #[test]
    fn tool_call_format_duration() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let call = ToolCall::new("t1", "test").with_duration(500);
        assert_eq!(call.format_duration(), "500ms");

        let call = ToolCall::new("t1", "test").with_duration(2500);
        assert_eq!(call.format_duration(), "2.5s");

        let call = ToolCall::new("t1", "test").with_duration(125000);
        assert_eq!(call.format_duration(), "2m5s");
    }

    #[test]
    fn tool_call_render_summary() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let call = ToolCall::new("t1", "read_file")
            .with_status(ToolCallStatus::Success)
            .with_params("src/main.rs")
            .with_duration(150);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&call.render_summary());
        assert!(output.contains("read_file"));
        assert!(output.contains("src/main.rs"));
        assert!(output.contains("150ms"));
    }

    #[test]
    fn tool_call_render_summary_truncates_wide_params_on_display_width() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let call = ToolCall::new("t1", "read_file")
            .with_status(ToolCallStatus::Success)
            .with_params("路径/路径/路径/路径/路径/路径/路径/路径/路径/路径/路径/路径/路径");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&call.render_summary());

        assert!(output.contains("…"));
        assert!(output.contains("read_file"));
    }

    #[test]
    fn tool_call_expanded_detail_colors_diff_and_hides_long_result() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let result = [
            "@@ -1,2 +1,2 @@",
            "-old",
            "+new",
            "warning: check",
            "error: failed",
            "ok",
            "hidden line",
        ]
        .join("\n");
        let mut call = ToolCall::new("t1", "bash")
            .with_status(ToolCallStatus::Failed)
            .with_result(result);
        call.expanded = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 16).unwrap(),
            crate::RenderOptions::terminal(),
        );

        let output = renderer.render(&call.render_detail());

        assert!(output.contains("\x1b["));
        assert!(output.contains("-old"));
        assert!(output.contains("+new"));
        assert!(output.contains("... 1 more lines"));
        assert!(!output.contains("hidden line"));
    }

    #[test]
    fn grouped_tool_calls_basic() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut group = GroupedToolCalls::new().with_title("Reading files");
        group.push(ToolCall::new("t1", "read_file").with_status(ToolCallStatus::Success));
        group.push(ToolCall::new("t2", "read_file").with_status(ToolCallStatus::Running));

        assert_eq!(group.total_count(), 2);
        assert_eq!(group.completed_count(), 1);
        assert!(!group.all_done());
    }

    #[test]
    fn grouped_tool_calls_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut group = GroupedToolCalls::new();
        assert!(!group.collapsed);
        group.toggle();
        assert!(group.collapsed);
        group.toggle();
        assert!(!group.collapsed);
    }

    #[test]
    fn grouped_tool_calls_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut group = GroupedToolCalls::new().with_title("Test group");
        group.push(ToolCall::new("t1", "tool_a").with_status(ToolCallStatus::Success));
        group.push(ToolCall::new("t2", "tool_b").with_status(ToolCallStatus::Success));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&group.render());
        assert!(output.contains("Test group"));
        assert!(output.contains("tool_a"));
        assert!(output.contains("tool_b"));
    }

    #[test]
    fn grouped_tool_calls_collapsed_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut group = GroupedToolCalls::new();
        group.push(ToolCall::new("t1", "tool").with_status(ToolCallStatus::Success));
        group.collapsed = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&group.render());
        assert!(output.contains("▶"));
        assert!(!output.contains("tool")); // 折叠时不显示详情
    }

    #[test]
    fn collapsed_content_basic() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = CollapsedContent::new(
            "read_file",
            "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8",
        );
        assert_eq!(content.total_lines, 8);
        assert!(!content.expanded);
    }

    #[test]
    fn collapsed_content_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut content = CollapsedContent::new("test", "a\nb\nc");
        content.toggle();
        assert!(content.expanded);
        content.toggle();
        assert!(!content.expanded);
    }

    #[test]
    fn collapsed_content_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = CollapsedContent::new(
            "read_file",
            "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10",
        )
        .with_show_lines(3);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&content.render());
        assert!(output.contains("read_file"));
        assert!(output.contains("10 lines"));
        assert!(output.contains("7 hidden"));
        assert!(output.contains("more lines"));
    }

    #[test]
    fn collapsed_content_expanded_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut content = CollapsedContent::new("test", "line1\nline2\nline3").with_show_lines(1);
        content.expanded = true;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&content.render());
        assert!(output.contains("line1"));
        assert!(output.contains("line2"));
        assert!(output.contains("line3"));
    }

    #[test]
    fn tool_progress_indicator_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut progress =
            ToolProgressIndicator::new("read_file").with_message("Reading src/main.rs");
        progress.elapsed_ms = 1500;

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&progress.render());
        assert!(output.contains("read_file"));
        assert!(output.contains("Reading src/main.rs"));
        assert!(output.contains("1.5s"));
    }

    #[test]
    fn tool_progress_tick() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut progress = ToolProgressIndicator::new("test");
        assert_eq!(progress.frame, 0);
        progress.tick();
        assert_eq!(progress.frame, 1);
        progress.tick();
        assert_eq!(progress.frame, 2);
        progress.tick();
        assert_eq!(progress.frame, 3);
        progress.tick();
        assert_eq!(progress.frame, 0); // wraps
    }

    #[test]
    fn tool_call_with_output_lines() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let call = ToolCall::new("t1", "bash")
            .with_status(ToolCallStatus::Success)
            .with_output_lines(42)
            .with_duration(3000);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&call.render_summary());
        assert!(output.contains("42 lines"));
        assert!(output.contains("3.0s"));
    }
}
