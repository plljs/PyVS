//! 工具调用分组显示组件。
//!
//! 对齐 TypeScript 的 GroupedToolUseContent，支持工具调用折叠/展开、分组显示。

use crate::{TextStyle, TuiColor, UiNode};

/// 工具调用分组状态。
#[derive(Debug, Clone, PartialEq)]
pub struct GroupedToolUseState {
    /// 分组内的工具调用列表。
    pub items: Vec<GroupedToolItem>,
    /// 是否折叠。
    pub collapsed: bool,
    /// 分组标题。
    pub title: String,
    /// 分组类型。
    pub group_type: ToolGroupType,
}

/// 工具调用条目。
#[derive(Debug, Clone, PartialEq)]
pub struct GroupedToolItem {
    /// 工具名称。
    pub tool_name: String,
    /// 输入摘要。
    pub input_summary: Option<String>,
    /// 状态。
    pub status: ToolItemStatus,
    /// 结果摘要。
    pub result_summary: Option<String>,
    /// 耗时（毫秒）。
    pub elapsed_ms: u64,
    /// 是否错误。
    pub is_error: bool,
}

/// 工具条目状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolItemStatus {
    /// 请求中。
    Requested,
    /// 运行中。
    Running,
    /// 完成。
    Done,
    /// 失败。
    Failed,
    /// 拒绝。
    Rejected,
    /// 取消。
    Canceled,
}

impl ToolItemStatus {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            ToolItemStatus::Requested => TuiColor::Dim,
            ToolItemStatus::Running => TuiColor::Suggestion,
            ToolItemStatus::Done => TuiColor::Success,
            ToolItemStatus::Failed => TuiColor::Error,
            ToolItemStatus::Rejected => TuiColor::Warning,
            ToolItemStatus::Canceled => TuiColor::Dim,
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            ToolItemStatus::Requested => "○",
            ToolItemStatus::Running => "⟳",
            ToolItemStatus::Done => "✓",
            ToolItemStatus::Failed => "✗",
            ToolItemStatus::Rejected => "⊘",
            ToolItemStatus::Canceled => "⊘",
        }
    }
}

/// 工具分组类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolGroupType {
    /// 连续工具调用。
    ToolCalls,
    /// 读取/搜索操作。
    ReadSearch,
    /// Hook 操作。
    Hooks,
    /// 混合操作。
    Mixed,
}

impl ToolGroupType {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            ToolGroupType::ToolCalls => "Tool Calls",
            ToolGroupType::ReadSearch => "Read/Search",
            ToolGroupType::Hooks => "Hooks",
            ToolGroupType::Mixed => "Operations",
        }
    }
}

impl GroupedToolUseState {
    /// 创建。
    pub fn new(title: impl Into<String>, group_type: ToolGroupType) -> Self {
        Self {
            items: Vec::new(),
            collapsed: true,
            title: title.into(),
            group_type,
        }
    }

    /// 添加工具调用。
    pub fn add_item(&mut self, item: GroupedToolItem) {
        self.items.push(item);
    }

    /// 切换折叠状态。
    pub fn toggle(&mut self) {
        self.collapsed = !self.collapsed;
    }

    /// 完成数量。
    pub fn done_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ToolItemStatus::Done)
            .count()
    }

    /// 运行中数量。
    pub fn running_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ToolItemStatus::Running)
            .count()
    }

    /// 失败数量。
    pub fn failed_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ToolItemStatus::Failed)
            .count()
    }

    /// 总耗时。
    pub fn total_elapsed_ms(&self) -> u64 {
        self.items.iter().map(|i| i.elapsed_ms).sum()
    }

    /// 渲染折叠视图。
    fn render_collapsed(&self) -> UiNode {
        let running = self.running_count();
        let failed = self.failed_count();
        let total = self.items.len();

        let status_icon = if running > 0 {
            "⟳"
        } else if failed > 0 {
            "✗"
        } else {
            "✓"
        };
        let status_color = if running > 0 {
            TuiColor::Suggestion
        } else if failed > 0 {
            TuiColor::Error
        } else {
            TuiColor::Success
        };

        let mut parts = vec![
            UiNode::styled_text(format!("{status_icon} "), TextStyle::color(status_color)),
            UiNode::styled_text(
                format!("{} ", poem_i18n::t_label(self.group_type.label())),
                TextStyle::bold(),
            ),
            UiNode::styled_text(format!("({total} calls)",), TextStyle::dim()),
        ];

        if running > 0 {
            parts.push(UiNode::styled_text(
                format!(" {running} running"),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        let elapsed = self.total_elapsed_ms();
        if elapsed > 0 {
            let secs = elapsed as f64 / 1000.0;
            parts.push(UiNode::styled_text(
                format!(" [{secs:.1}s]"),
                TextStyle::dim(),
            ));
        }

        parts.push(UiNode::styled_text(" ▶", TextStyle::dim()));
        UiNode::row(parts)
    }

    /// 渲染展开视图。
    fn render_expanded(&self) -> UiNode {
        let mut rows = Vec::new();

        // 标题行
        // 替换 ▶ 为 ▼
        rows.push(UiNode::row(vec![
            UiNode::styled_text("▼ ", TextStyle::dim()),
            UiNode::styled_text(
                format!("{} ", poem_i18n::t_label(self.group_type.label())),
                TextStyle::bold(),
            ),
            UiNode::styled_text(format!("({} calls)", self.items.len()), TextStyle::dim()),
        ]));

        // 工具调用列表
        for item in &self.items {
            let icon = item.status.icon();
            let color = item.status.color();
            let mut parts = vec![
                UiNode::styled_text(format!("  {icon} "), TextStyle::color(color)),
                UiNode::styled_text(&item.tool_name, TextStyle::default()),
            ];

            if let Some(ref summary) = item.input_summary {
                parts.push(UiNode::styled_text(
                    format!(" ({summary})"),
                    TextStyle::dim(),
                ));
            }

            if item.elapsed_ms > 0 {
                let secs = item.elapsed_ms as f64 / 1000.0;
                parts.push(UiNode::styled_text(
                    format!(" [{secs:.1}s]"),
                    TextStyle::dim(),
                ));
            }

            rows.push(UiNode::row(parts));

            // 结果摘要
            if let Some(ref result) = item.result_summary {
                let style = if item.is_error {
                    TextStyle::color(TuiColor::Error)
                } else {
                    TextStyle::dim()
                };
                rows.push(UiNode::styled_text(format!("    {result}"), style));
            }
        }

        UiNode::column(rows)
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if self.items.is_empty() {
            return UiNode::EmptyLine;
        }

        if self.collapsed {
            self.render_collapsed()
        } else {
            self.render_expanded()
        }
    }
}

/// 折叠的读取/搜索内容。
#[derive(Debug, Clone, PartialEq)]
pub struct CollapsedReadSearchState {
    /// 内容类型（file_read, search, grep 等）。
    pub content_type: String,
    /// 折叠的行数。
    pub lines: usize,
    /// 文件路径。
    pub file_path: Option<String>,
    /// 是否展开。
    pub expanded: bool,
    /// 展开后的内容。
    pub content: String,
}

impl CollapsedReadSearchState {
    /// 创建。
    pub fn new(content_type: impl Into<String>, lines: usize) -> Self {
        Self {
            content_type: content_type.into(),
            lines,
            file_path: None,
            expanded: false,
            content: String::new(),
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if self.expanded {
            let mut rows = Vec::new();
            if let Some(ref path) = self.file_path {
                rows.push(UiNode::styled_text(path, TextStyle::bold()));
            }
            for line in self.content.lines().take(100) {
                rows.push(UiNode::text(line));
            }
            if self.content.lines().count() > 100 {
                rows.push(UiNode::styled_text(
                    poem_i18n::t_with_params(
                        "tui.text.b79aebaa67d8",
                        &[("p0", &format!("{}", self.content.lines().count() - 100))],
                    ),
                    TextStyle::dim(),
                ));
            }
            UiNode::column(rows)
        } else {
            let path_str = self
                .file_path
                .as_deref()
                .map(|p| format!(" {p}"))
                .unwrap_or_default();
            UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.15b09795c0cf",
                    &[
                        ("p0", &format!("{}", self.content_type)),
                        ("p1", &format!("{}", path_str)),
                        ("p2", &format!("{}", self.lines)),
                    ],
                ),
                TextStyle::dim(),
            )
        }
    }
}

/// ExpandShellOutputContext - 展开 Shell 输出上下文。
#[derive(Debug, Clone, PartialEq)]
pub struct ExpandShellOutputState {
    /// 命令。
    pub command: String,
    /// 输出内容。
    pub output: String,
    /// 退出码。
    pub exit_code: Option<i32>,
    /// 是否展开。
    pub expanded: bool,
    /// 折叠时显示的行数。
    pub collapsed_lines: usize,
}

impl ExpandShellOutputState {
    /// 创建。
    pub fn new(command: impl Into<String>, output: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            output: output.into(),
            exit_code: None,
            expanded: false,
            collapsed_lines: 3,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        // 命令行
        let cmd_style = if self.exit_code == Some(0) {
            TextStyle::color(TuiColor::Success)
        } else if self.exit_code.is_some() {
            TextStyle::color(TuiColor::Error)
        } else {
            TextStyle::default()
        };
        rows.push(UiNode::row(vec![
            UiNode::styled_text("$ ", TextStyle::color(TuiColor::Suggestion)),
            UiNode::styled_text(&self.command, cmd_style),
        ]));

        let lines: Vec<&str> = self.output.lines().collect();
        let total = lines.len();

        if self.expanded || total <= self.collapsed_lines {
            for line in &lines {
                rows.push(UiNode::text(*line));
            }
        } else {
            for line in lines.iter().take(self.collapsed_lines) {
                rows.push(UiNode::text(*line));
            }
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params(
                    "tui.text.7bee9dc9f8ac",
                    &[("p0", &format!("{}", total - self.collapsed_lines))],
                ),
                TextStyle::dim(),
            ));
        }

        if let Some(code) = self.exit_code
            && code != 0
        {
            rows.push(UiNode::styled_text(
                poem_i18n::t_with_params("tui.text.d4624ef27cd2", &[("p0", &format!("{code}"))]),
                TextStyle::color(TuiColor::Error),
            ));
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_tool_use_collapsed() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = GroupedToolUseState::new("Read files", ToolGroupType::ReadSearch);
        state.add_item(GroupedToolItem {
            tool_name: "read_file".to_string(),
            input_summary: Some("src/main.rs".to_string()),
            status: ToolItemStatus::Done,
            result_summary: None,
            elapsed_ms: 150,
            is_error: false,
        });
        state.add_item(GroupedToolItem {
            tool_name: "read_file".to_string(),
            input_summary: Some("src/lib.rs".to_string()),
            status: ToolItemStatus::Done,
            result_summary: None,
            elapsed_ms: 200,
            is_error: false,
        });
        assert!(state.collapsed);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("2 calls"));
        assert!(output.contains("▶"));
    }

    #[test]
    fn grouped_tool_use_expanded() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = GroupedToolUseState::new("Tools", ToolGroupType::ToolCalls);
        state.add_item(GroupedToolItem {
            tool_name: "bash".to_string(),
            input_summary: Some("ls -la".to_string()),
            status: ToolItemStatus::Done,
            result_summary: Some("42 files".to_string()),
            elapsed_ms: 500,
            is_error: false,
        });
        state.collapsed = false;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("bash"));
        assert!(output.contains("42 files"));
        assert!(output.contains("▼"));
    }

    #[test]
    fn grouped_tool_use_running() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = GroupedToolUseState::new("Tools", ToolGroupType::ToolCalls);
        state.add_item(GroupedToolItem {
            tool_name: "bash".to_string(),
            input_summary: None,
            status: ToolItemStatus::Running,
            result_summary: None,
            elapsed_ms: 0,
            is_error: false,
        });
        assert_eq!(state.running_count(), 1);
        assert_eq!(state.done_count(), 0);
    }

    #[test]
    fn collapsed_read_search() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = CollapsedReadSearchState::new("file_read", 50);
        state.file_path = Some("src/main.rs".to_string());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("file_read"));
        assert!(output.contains("50 lines"));
        assert!(output.contains("src/main.rs"));
    }

    #[test]
    fn expand_shell_output() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = ExpandShellOutputState::new("echo hello", "hello\nworld\nfoo\nbar\nbaz");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("echo hello"));
        assert!(output.contains("more lines"));
    }

    #[test]
    fn tool_item_status() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(ToolItemStatus::Done.icon(), "✓");
        assert_eq!(ToolItemStatus::Failed.color(), TuiColor::Error);
    }
}
