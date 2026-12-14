use crate::{TextStyle, TuiColor, TuiError, UiNode};
use poem_i18n::t;

/// Diff 行类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    /// 上下文行。
    Context,
    /// 新增行。
    Added,
    /// 删除行。
    Removed,
}

/// Diff 行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    /// 行类型。
    pub kind: DiffLineKind,
    /// 行文本。
    pub text: String,
    /// 原文件行号（可选）。
    pub old_line: Option<usize>,
    /// 新文件行号（可选）。
    pub new_line: Option<usize>,
}

impl DiffLine {
    /// 创建 diff 行。
    pub fn new(kind: DiffLineKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            old_line: None,
            new_line: None,
        }
    }

    /// 设置行号。
    pub fn with_line_numbers(mut self, old: Option<usize>, new: Option<usize>) -> Self {
        self.old_line = old;
        self.new_line = new;
        self
    }
}

/// Diff 视图模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffViewMode {
    /// 统一 diff（默认）。
    Unified,
    /// 并排 diff。
    SideBySide,
}

/// Diff 折叠块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffFoldBlock {
    /// 起始行索引（包含）。
    pub start: usize,
    /// 结束行索引（不包含）。
    pub end: usize,
    /// 是否折叠。
    pub collapsed: bool,
    /// 上下文行数（折叠时显示的前后行数）。
    pub context_lines: usize,
}

/// Diff 视图状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffViewState {
    /// 文件路径。
    pub file_path: String,
    /// diff 行。
    pub lines: Vec<DiffLine>,
    /// 视图模式。
    pub mode: DiffViewMode,
    /// 滚动偏移。
    pub offset: usize,
    /// 可见行数。
    pub visible_rows: usize,
    /// 是否显示行号。
    pub show_line_numbers: bool,
    /// 折叠块列表。
    pub fold_blocks: Vec<DiffFoldBlock>,
    /// 是否全部展开。
    pub all_expanded: bool,
}

impl DiffViewState {
    /// 创建 diff 视图。
    pub fn new(
        file_path: impl Into<String>,
        lines: Vec<DiffLine>,
        visible_rows: usize,
    ) -> Result<Self, TuiError> {
        if visible_rows == 0 {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.visibleRowsMustBePositive"),
            });
        }
        Ok(Self {
            file_path: file_path.into(),
            lines,
            mode: DiffViewMode::Unified,
            offset: 0,
            visible_rows,
            show_line_numbers: false,
            fold_blocks: Vec::new(),
            all_expanded: true,
        })
    }

    /// 设置视图模式。
    pub fn with_mode(mut self, mode: DiffViewMode) -> Self {
        self.mode = mode;
        self
    }

    /// 启用行号。
    pub fn with_line_numbers(mut self) -> Self {
        self.show_line_numbers = true;
        self
    }

    /// 向下滚动。
    pub fn scroll_down(&mut self) {
        let max = self.lines.len().saturating_sub(self.visible_rows);
        self.offset = (self.offset + 1).min(max);
    }

    /// 向上滚动。
    pub fn scroll_up(&mut self) {
        self.offset = self.offset.saturating_sub(1);
    }

    /// 返回可见行。
    pub fn visible_lines(&self) -> &[DiffLine] {
        let end = (self.offset + self.visible_rows).min(self.lines.len());
        &self.lines[self.offset..end]
    }

    /// 统计新增/删除行数。
    pub fn stats(&self) -> (usize, usize) {
        let added = self
            .lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Added)
            .count();
        let removed = self
            .lines
            .iter()
            .filter(|l| l.kind == DiffLineKind::Removed)
            .count();
        (added, removed)
    }

    /// 自动检测可折叠的上下文块。
    ///
    /// 连续的上下文行（非新增/删除）超过 `threshold` 行时，创建折叠块。
    pub fn detect_fold_blocks(&mut self, threshold: usize) {
        self.fold_blocks.clear();
        let mut context_start: Option<usize> = None;
        for (i, line) in self.lines.iter().enumerate() {
            if line.kind == DiffLineKind::Context {
                if context_start.is_none() {
                    context_start = Some(i);
                }
            } else {
                if let Some(start) = context_start {
                    let len = i - start;
                    if len > threshold {
                        self.fold_blocks.push(DiffFoldBlock {
                            start,
                            end: i,
                            collapsed: true,
                            context_lines: 3,
                        });
                    }
                }
                context_start = None;
            }
        }
        // 处理末尾的上下文块
        if let Some(start) = context_start {
            let len = self.lines.len() - start;
            if len > threshold {
                self.fold_blocks.push(DiffFoldBlock {
                    start,
                    end: self.lines.len(),
                    collapsed: true,
                    context_lines: 3,
                });
            }
        }
        self.all_expanded = false;
    }

    /// 切换指定折叠块的折叠状态。
    pub fn toggle_fold(&mut self, block_index: usize) {
        if let Some(block) = self.fold_blocks.get_mut(block_index) {
            block.collapsed = !block.collapsed;
        }
        self.all_expanded = self.fold_blocks.iter().all(|b| !b.collapsed);
    }

    /// 展开所有折叠块。
    pub fn expand_all(&mut self) {
        for block in &mut self.fold_blocks {
            block.collapsed = false;
        }
        self.all_expanded = true;
    }

    /// 折叠所有折叠块。
    pub fn collapse_all(&mut self) {
        for block in &mut self.fold_blocks {
            block.collapsed = true;
        }
        self.all_expanded = false;
    }

    /// 获取可见行（考虑折叠）。
    pub fn visible_lines_with_folds(&self) -> Vec<&DiffLine> {
        if self.all_expanded || self.fold_blocks.is_empty() {
            return self.visible_lines().iter().collect();
        }

        let mut result = Vec::new();
        let visible_end = (self.offset + self.visible_rows).min(self.lines.len());
        for i in self.offset..visible_end {
            // 检查是否在折叠块内
            let mut visible = true;
            for block in &self.fold_blocks {
                if block.collapsed && i >= block.start && i < block.end {
                    // 只显示上下文行
                    let dist_from_start = i - block.start;
                    let dist_from_end = block.end.saturating_sub(1).saturating_sub(i);
                    if dist_from_start >= block.context_lines
                        && dist_from_end >= block.context_lines
                    {
                        visible = false;
                    }
                    break;
                }
            }
            if visible {
                result.push(&self.lines[i]);
            }
        }
        result
    }

    /// 渲染 diff 视图。
    pub fn render(&self) -> UiNode {
        match self.mode {
            DiffViewMode::Unified => self.render_unified(),
            DiffViewMode::SideBySide => self.render_side_by_side(),
        }
    }

    fn render_unified(&self) -> UiNode {
        let mut rows = Vec::new();

        // 文件头
        let (added, removed) = self.stats();
        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.file_path, TextStyle::bold()),
            UiNode::styled_text(format!(" (+{added}, -{removed})"), TextStyle::dim()),
        ]));
        rows.push(UiNode::EmptyLine);

        // diff 行
        for line in self.visible_lines() {
            let (prefix, style) = match line.kind {
                DiffLineKind::Context => (" ", TextStyle::default()),
                DiffLineKind::Added => ("+", TextStyle::color(TuiColor::Success)),
                DiffLineKind::Removed => ("-", TextStyle::color(TuiColor::Error)),
            };
            let line_num = if self.show_line_numbers {
                let old = line
                    .old_line
                    .map(|n| format!("{n:>4}"))
                    .unwrap_or_else(|| "    ".to_string());
                let new = line
                    .new_line
                    .map(|n| format!("{n:>4}"))
                    .unwrap_or_else(|| "    ".to_string());
                format!("{old} {new} ")
            } else {
                String::new()
            };
            rows.push(UiNode::styled_text(
                format!("{line_num}{prefix}{}", line.text),
                style,
            ));
        }

        UiNode::column(rows)
    }

    fn render_side_by_side(&self) -> UiNode {
        let mut rows = Vec::new();

        // 文件头
        rows.push(UiNode::styled_text(&self.file_path, TextStyle::bold()));
        rows.push(UiNode::EmptyLine);

        // 并排渲染
        for line in self.visible_lines() {
            let (left, right, style) = match line.kind {
                DiffLineKind::Context => (
                    format!("  {}", line.text),
                    format!("  {}", line.text),
                    TextStyle::default(),
                ),
                DiffLineKind::Added => (
                    "  ".to_string(),
                    format!("+ {}", line.text),
                    TextStyle::color(TuiColor::Success),
                ),
                DiffLineKind::Removed => (
                    format!("- {}", line.text),
                    "  ".to_string(),
                    TextStyle::color(TuiColor::Error),
                ),
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(format!("{left:<40}"), style.clone()),
                UiNode::text(" │ "),
                UiNode::styled_text(right, style),
            ]));
        }

        UiNode::column(rows)
    }
}

/// 渲染简单 diff 视图（向后兼容）。
pub fn diff_view(file_path: impl Into<String>, lines: &[DiffLine]) -> UiNode {
    let mut rows = vec![UiNode::styled_text(file_path, TextStyle::bold())];
    rows.extend(lines.iter().map(|line| {
        let (prefix, style) = match line.kind {
            DiffLineKind::Context => (" ", TextStyle::dim()),
            DiffLineKind::Added => ("+", TextStyle::color(TuiColor::Success)),
            DiffLineKind::Removed => ("-", TextStyle::color(TuiColor::Error)),
        };
        UiNode::styled_text(format!("{prefix}{}", line.text), style)
    }));
    UiNode::column(rows)
}

/// 渲染 diff 统计摘要。
pub fn diff_stats_summary(added: usize, removed: usize) -> UiNode {
    UiNode::row(vec![
        UiNode::styled_text(format!("+{added}"), TextStyle::color(TuiColor::Success)),
        UiNode::text(" "),
        UiNode::styled_text(format!("-{removed}"), TextStyle::color(TuiColor::Error)),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_lines() -> Vec<DiffLine> {
        vec![
            DiffLine::new(DiffLineKind::Context, "fn main() {"),
            DiffLine::new(DiffLineKind::Removed, "    old_function();"),
            DiffLine::new(DiffLineKind::Added, "    new_function();"),
            DiffLine::new(DiffLineKind::Added, "    another_function();"),
            DiffLine::new(DiffLineKind::Context, "}"),
        ]
    }

    #[test]
    fn diff_view_unified_snapshot() {
        let state = DiffViewState::new("src/main.rs", sample_lines(), 10).unwrap();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("src/main.rs"), "output: {output}");
        assert!(output.contains("new_function"), "output: {output}");
        assert!(output.contains("old_function"), "output: {output}");
    }

    #[test]
    fn diff_view_side_by_side_snapshot() {
        let state = DiffViewState::new("src/main.rs", sample_lines(), 10)
            .unwrap()
            .with_mode(DiffViewMode::SideBySide);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("src/main.rs"));
    }

    #[test]
    fn diff_view_with_line_numbers() {
        let lines = vec![
            DiffLine::new(DiffLineKind::Context, "line1").with_line_numbers(Some(1), Some(1)),
            DiffLine::new(DiffLineKind::Added, "line2").with_line_numbers(None, Some(2)),
            DiffLine::new(DiffLineKind::Removed, "line3").with_line_numbers(Some(2), None),
        ];
        let state = DiffViewState::new("test.rs", lines, 10)
            .unwrap()
            .with_line_numbers();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("test.rs"));
    }

    #[test]
    fn diff_view_scroll() {
        let lines: Vec<DiffLine> = (0..20)
            .map(|i| DiffLine::new(DiffLineKind::Context, format!("line {i}")))
            .collect();
        let mut state = DiffViewState::new("test.rs", lines, 5).unwrap();
        assert_eq!(state.visible_lines().len(), 5);
        state.scroll_down();
        assert_eq!(state.offset, 1);
        state.scroll_up();
        assert_eq!(state.offset, 0);
    }

    #[test]
    fn diff_view_stats() {
        let state = DiffViewState::new("test.rs", sample_lines(), 10).unwrap();
        let (added, removed) = state.stats();
        assert_eq!(added, 2);
        assert_eq!(removed, 1);
    }

    #[test]
    fn diff_view_rejects_zero_rows() {
        assert!(DiffViewState::new("test.rs", vec![], 0).is_err());
    }

    #[test]
    fn diff_view_simple_snapshot() {
        let lines = vec![
            DiffLine::new(DiffLineKind::Context, "fn main() {"),
            DiffLine::new(DiffLineKind::Removed, "old();"),
            DiffLine::new(DiffLineKind::Added, "new();"),
        ];
        let node = diff_view("src/main.rs", &lines);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("src/main.rs"));
        assert!(output.contains("+new()"));
        assert!(output.contains("-old()"));
    }

    #[test]
    fn diff_stats_summary_snapshot() {
        let node = diff_stats_summary(5, 3);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(20, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);
        assert!(output.contains("+5"));
        assert!(output.contains("-3"));
    }

    /// 校验折叠块检测。
    #[test]
    fn diff_fold_detect() {
        let mut lines: Vec<DiffLine> = Vec::new();
        // 10 行上下文
        for i in 0..10 {
            lines.push(DiffLine::new(DiffLineKind::Context, format!("context {i}")));
        }
        // 2 行变更
        lines.push(DiffLine::new(DiffLineKind::Added, "added"));
        lines.push(DiffLine::new(DiffLineKind::Removed, "removed"));
        // 10 行上下文
        for i in 0..10 {
            lines.push(DiffLine::new(DiffLineKind::Context, format!("context {i}")));
        }

        let mut state = DiffViewState::new("test.rs", lines, 30).unwrap();
        state.detect_fold_blocks(5);
        assert_eq!(state.fold_blocks.len(), 2);
        assert!(state.fold_blocks[0].collapsed);
        assert!(state.fold_blocks[1].collapsed);
        assert!(!state.all_expanded);
    }

    /// 校验折叠/展开切换。
    #[test]
    fn diff_fold_toggle() {
        let mut lines: Vec<DiffLine> = Vec::new();
        for i in 0..10 {
            lines.push(DiffLine::new(DiffLineKind::Context, format!("context {i}")));
        }
        lines.push(DiffLine::new(DiffLineKind::Added, "added"));

        let mut state = DiffViewState::new("test.rs", lines, 20).unwrap();
        state.detect_fold_blocks(5);
        assert!(state.fold_blocks[0].collapsed);

        state.toggle_fold(0);
        assert!(!state.fold_blocks[0].collapsed);
        assert!(state.all_expanded);

        state.toggle_fold(0);
        assert!(state.fold_blocks[0].collapsed);
        assert!(!state.all_expanded);
    }

    /// 校验展开/折叠全部。
    #[test]
    fn diff_fold_expand_collapse_all() {
        let mut lines: Vec<DiffLine> = Vec::new();
        for i in 0..10 {
            lines.push(DiffLine::new(DiffLineKind::Context, format!("ctx {i}")));
        }
        lines.push(DiffLine::new(DiffLineKind::Added, "change"));
        for i in 0..10 {
            lines.push(DiffLine::new(DiffLineKind::Context, format!("ctx {i}")));
        }

        let mut state = DiffViewState::new("test.rs", lines, 30).unwrap();
        state.detect_fold_blocks(5);
        assert!(!state.all_expanded);

        state.expand_all();
        assert!(state.all_expanded);
        assert!(state.fold_blocks.iter().all(|b| !b.collapsed));

        state.collapse_all();
        assert!(!state.all_expanded);
        assert!(state.fold_blocks.iter().all(|b| b.collapsed));
    }

    /// 校验折叠后可见行过滤。
    #[test]
    fn diff_fold_visible_lines() {
        let mut lines: Vec<DiffLine> = Vec::new();
        // 20 行上下文
        for i in 0..20 {
            lines.push(DiffLine::new(DiffLineKind::Context, format!("ctx {i}")));
        }
        lines.push(DiffLine::new(DiffLineKind::Added, "change"));

        let mut state = DiffViewState::new("test.rs", lines, 30).unwrap();
        state.detect_fold_blocks(5);
        // 折叠后可见行应该少于全部行
        let visible = state.visible_lines_with_folds();
        assert!(visible.len() < 21);

        // 展开后应看到所有行
        state.expand_all();
        let visible = state.visible_lines_with_folds();
        assert_eq!(visible.len(), 21);
    }
}
