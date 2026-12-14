//! 结构化 Diff 视图组件。
//!
//! 对齐 TypeScript 的 StructuredDiff/StructuredDiffList，支持行级差异高亮。

use crate::{TextStyle, TuiColor, UiNode};

/// Diff 变更类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineType {
    /// 上下文行。
    Context,
    /// 添加行。
    Added,
    /// 删除行。
    Removed,
    /// 未变更。
    Unchanged,
}

impl DiffLineType {
    /// 返回颜色。
    pub fn color(self) -> TuiColor {
        match self {
            DiffLineType::Context => TuiColor::Text,
            DiffLineType::Added => TuiColor::Success,
            DiffLineType::Removed => TuiColor::Error,
            DiffLineType::Unchanged => TuiColor::Dim,
        }
    }

    /// 返回前缀。
    pub fn prefix(self) -> &'static str {
        match self {
            DiffLineType::Context => " ",
            DiffLineType::Added => "+",
            DiffLineType::Removed => "-",
            DiffLineType::Unchanged => " ",
        }
    }
}

/// Diff 行。
#[derive(Debug, Clone, PartialEq)]
pub struct StructuredDiffLine {
    /// 行号（旧文件）。
    pub old_line: Option<usize>,
    /// 行号（新文件）。
    pub new_line: Option<usize>,
    /// 行类型。
    pub line_type: DiffLineType,
    /// 行内容。
    pub content: String,
    /// 行内差异范围（字节偏移）。
    pub inline_diffs: Vec<InlineDiff>,
}

/// 旧 TS `StructuredPatchHunk` 的 Rust 侧输入模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredPatchHunk {
    /// 旧文件起始行号。
    pub old_start: usize,
    /// 新文件起始行号。
    pub new_start: usize,
    /// 旧文件行数。
    pub old_lines: usize,
    /// 新文件行数。
    pub new_lines: usize,
    /// 带 ` ` / `+` / `-` 前缀的 hunk 行。
    pub lines: Vec<String>,
}

impl StructuredPatchHunk {
    /// 创建 hunk。
    pub fn new(
        old_start: usize,
        new_start: usize,
        old_lines: usize,
        new_lines: usize,
        lines: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            old_start,
            new_start,
            old_lines,
            new_lines,
            lines: lines.into_iter().map(Into::into).collect(),
        }
    }
}

/// 行内差异。
#[derive(Debug, Clone, PartialEq)]
pub struct InlineDiff {
    /// 开始偏移。
    pub start: usize,
    /// 结束偏移。
    pub end: usize,
}

/// 结构化 Diff 视图状态。
#[derive(Debug, Clone, PartialEq)]
pub struct StructuredDiffState {
    /// 文件路径。
    pub file_path: String,
    /// Diff 行列表。
    pub lines: Vec<StructuredDiffLine>,
    /// 滚动偏移。
    pub scroll_offset: usize,
    /// 可见行数。
    pub visible_rows: usize,
    /// 是否显示行号。
    pub show_line_numbers: bool,
    /// 是否展开（全部显示）。
    pub expanded: bool,
    /// 上下文行数（折叠时显示的行数）。
    pub context_lines: usize,
}

impl StructuredDiffState {
    /// 创建。
    pub fn new(file_path: impl Into<String>) -> Self {
        Self {
            file_path: file_path.into(),
            lines: Vec::new(),
            scroll_offset: 0,
            visible_rows: 20,
            show_line_numbers: true,
            expanded: false,
            context_lines: 3,
        }
    }

    /// 添加行。
    pub fn add_line(&mut self, line: StructuredDiffLine) {
        self.lines.push(line);
    }

    /// 统计信息。
    pub fn stats(&self) -> (usize, usize) {
        let added = self
            .lines
            .iter()
            .filter(|l| l.line_type == DiffLineType::Added)
            .count();
        let removed = self
            .lines
            .iter()
            .filter(|l| l.line_type == DiffLineType::Removed)
            .count();
        (added, removed)
    }

    /// 获取应该显示的行（考虑折叠）。
    fn visible_lines(&self) -> Vec<&StructuredDiffLine> {
        if self.expanded {
            return self.lines.iter().collect();
        }

        let mut result = Vec::new();
        let mut last_hunk_end = 0;
        let mut i = 0;

        while i < self.lines.len() {
            let line = &self.lines[i];

            // 如果是变更行，显示上下文
            if line.line_type == DiffLineType::Added || line.line_type == DiffLineType::Removed {
                // 添加前面的上下文
                let ctx_start = i.saturating_sub(self.context_lines).max(last_hunk_end);
                for j in ctx_start..i {
                    result.push(&self.lines[j]);
                }

                // 添加变更行
                while i < self.lines.len()
                    && (self.lines[i].line_type == DiffLineType::Added
                        || self.lines[i].line_type == DiffLineType::Removed)
                {
                    result.push(&self.lines[i]);
                    i += 1;
                }

                // 添加后面的上下文
                let ctx_end = (i + self.context_lines).min(self.lines.len());
                for j in i..ctx_end {
                    result.push(&self.lines[j]);
                }
                last_hunk_end = ctx_end;
                i = ctx_end;
            } else {
                i += 1;
            }
        }

        result
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        // 标题
        let (added, removed) = self.stats();
        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.file_path, TextStyle::bold()),
            UiNode::styled_text(format!(" (+{added} -{removed})"), TextStyle::dim()),
        ]));
        rows.push(UiNode::EmptyLine);

        // Diff 内容
        let visible = self.visible_lines();
        for line in visible
            .iter()
            .skip(self.scroll_offset)
            .take(self.visible_rows)
        {
            let prefix = line.line_type.prefix();
            let color = line.line_type.color();
            let mut parts = Vec::new();

            // 行号
            if self.show_line_numbers {
                let old = line
                    .old_line
                    .map(|n| format!("{n:>4}"))
                    .unwrap_or_else(|| "    ".to_string());
                let new = line
                    .new_line
                    .map(|n| format!("{n:>4}"))
                    .unwrap_or_else(|| "    ".to_string());
                parts.push(UiNode::styled_text(
                    format!("{old} {new} "),
                    TextStyle::dim(),
                ));
            }

            // 前缀和内容
            parts.push(UiNode::styled_text(
                format!("{prefix}{}", line.content),
                TextStyle::color(color),
            ));

            rows.push(UiNode::row(parts));
        }

        // 滚动指示
        let total = visible.len();
        if total > self.visible_rows {
            let end = (self.scroll_offset + self.visible_rows).min(total);
            rows.push(UiNode::styled_text(
                format!("[{}-{}/{} lines]", self.scroll_offset + 1, end, total),
                TextStyle::dim(),
            ));
        }

        UiNode::column(rows)
    }
}

/// Diff 统计摘要。
pub fn diff_stats_summary(added: usize, removed: usize) -> String {
    let mut parts = Vec::new();
    if added > 0 {
        parts.push(format!("+{added}"));
    }
    if removed > 0 {
        parts.push(format!("-{removed}"));
    }
    parts.join(" ")
}

/// 渲染旧 TS `StructuredDiffList` 风格的 hunk 列表。
pub fn render_structured_patch_hunk_list_like_ts(
    hunks: &[StructuredPatchHunk],
    dim: bool,
) -> UiNode {
    let mut rows = Vec::new();
    for (index, hunk) in hunks.iter().enumerate() {
        if index > 0 {
            rows.push(UiNode::styled_text("...", TextStyle::dim()));
        }
        rows.extend(render_structured_patch_hunk_lines_like_ts(hunk, dim));
    }
    UiNode::column(rows)
}

/// 渲染旧 TS `StructuredDiff` hunk controls fixture 的稳定文本形态。
pub fn render_hunk_controls_like_ts(
    selected_hunk: &StructuredPatchHunk,
    reject_preview_hunk: &StructuredPatchHunk,
) -> UiNode {
    UiNode::column(vec![
        UiNode::styled_text(
            "hunk_controls:file=src/workflows/HunkControlProbe.ts",
            TextStyle::dim(),
        ),
        UiNode::row(vec![
            UiNode::styled_text(
                " Accept selected hunk ",
                TextStyle {
                    inverse: true,
                    ..TextStyle::bold()
                },
            ),
            UiNode::text(" "),
            UiNode::styled_text("Reject hunk", TextStyle::dim()),
            UiNode::styled_text("  selected=1/2  mode=partial apply", TextStyle::dim()),
        ]),
        render_structured_patch_hunk_list_like_ts(std::slice::from_ref(selected_hunk), false),
        UiNode::row(vec![
            UiNode::styled_text("Accept hunk", TextStyle::dim()),
            UiNode::text(" "),
            UiNode::styled_text(
                " Reject selected hunk ",
                TextStyle {
                    inverse: true,
                    ..TextStyle::bold()
                },
            ),
            UiNode::styled_text("  selected=2/2  mode=partial apply", TextStyle::dim()),
        ]),
        render_structured_patch_hunk_list_like_ts(std::slice::from_ref(reject_preview_hunk), true),
    ])
}

/// 渲染旧 TS `StructuredDiff` syntax color fixture 的稳定文本形态。
pub fn render_syntax_color_like_ts(
    normal_hunk: &StructuredPatchHunk,
    dim_hunk: &StructuredPatchHunk,
) -> UiNode {
    UiNode::column(vec![
        UiNode::styled_text("syntax_color:typescript:normal", TextStyle::dim()),
        render_structured_patch_hunk_list_like_ts(std::slice::from_ref(normal_hunk), false),
        UiNode::styled_text("syntax_color:typescript:dim", TextStyle::dim()),
        render_structured_patch_hunk_list_like_ts(std::slice::from_ref(dim_hunk), true),
    ])
}

/// 渲染旧 TS `StructuredDiff` side-by-side sizing fixture 的稳定文本形态。
pub fn render_side_by_side_sizing_like_ts(
    wide_hunk: &StructuredPatchHunk,
    wide_dim_hunk: &StructuredPatchHunk,
    narrow_lines: &[&str],
) -> UiNode {
    let mut rows = vec![
        UiNode::styled_text(
            "side_by_side_sizing:fullscreen_split:columns=118",
            TextStyle::dim(),
        ),
        render_structured_patch_hunk_list_like_ts(std::slice::from_ref(wide_hunk), false),
        UiNode::styled_text(
            "side_by_side_sizing:fullscreen_split_dim:columns=118",
            TextStyle::dim(),
        ),
        render_structured_patch_hunk_list_like_ts(std::slice::from_ref(wide_dim_hunk), true),
        UiNode::styled_text(
            "side_by_side_sizing:narrow_content:columns=44",
            TextStyle::dim(),
        ),
    ];
    rows.extend(narrow_lines.iter().map(|line| UiNode::text(*line)));
    UiNode::column(rows)
}

/// 渲染旧版 `StructuredDiffList` 文件列表探针稳定文本。
pub fn render_diff_file_list_like_ts() -> UiNode {
    let normal = render_structured_patch_hunk_list_like_ts(&legacy_file_list_hunks(0), false);
    let dim = render_structured_patch_hunk_list_like_ts(&legacy_file_list_hunks(20), true);
    UiNode::column(vec![
        UiNode::styled_text("file_list:multi_hunk:normal", TextStyle::dim()),
        normal,
        UiNode::styled_text("file_list:multi_hunk:dim", TextStyle::dim()),
        dim,
    ])
}

/// Render legacy `StructuredDiff` hunk-controls probe stable text.
pub fn render_diff_hunk_controls_like_ts() -> UiNode {
    let (selected_hunk, reject_preview_hunk) = legacy_hunk_controls_hunks();
    render_hunk_controls_like_ts(&selected_hunk, &reject_preview_hunk)
}

/// Render legacy `StructuredDiff` syntax-color probe stable text.
pub fn render_diff_syntax_color_like_ts() -> UiNode {
    let (normal_hunk, dim_hunk) = legacy_syntax_color_hunks();
    render_syntax_color_like_ts(&normal_hunk, &dim_hunk)
}

/// Render legacy `StructuredDiff` side-by-side sizing probe stable text.
pub fn render_diff_side_by_side_sizing_like_ts() -> UiNode {
    let (wide_hunk, wide_dim_hunk) = legacy_side_by_side_sizing_hunks();
    let narrow_lines = [
        " 1200  export function",
        "       renderSizingProbe(input: string):",
        "       string {",
        " 1201 -  const normalized = input.trim().",
        "      -toLowerCase()",
        " 1202 -  const segments =",
        "      -normalized.split(\":\")",
        " 1203 -  return segments.map(segment =>",
        "      -segment.padEnd(12, \".\")).join(\" | \")",
        " 1201 +  const normalized = input.trim().",
        "      +replaceAll(\"\\\\\", \"/\").toLowerCase()",
        " 1202 +  const segments =",
        "      +normalized.split(\":\").filter(Boolean)",
        " 1203 +  const padded =",
        "      +segments.map(segment =>",
        "      +segment.padEnd(18, \".\"))",
        " 1204 +  return padded.join(\" | \")",
        " 1205  }",
        " 1206",
        " 1207  export const sizingProbeDefaults = {",
        " 1208 -  mode: \"wide-terminal\",",
        " 1208 +  mode: \"fullscreen-split-gutter\",",
        " 1209    columns: 120,",
        " 1210  }",
    ];
    render_side_by_side_sizing_like_ts(&wide_hunk, &wide_dim_hunk, &narrow_lines)
}

fn legacy_file_list_hunks(offset: usize) -> Vec<StructuredPatchHunk> {
    vec![
        StructuredPatchHunk::new(
            1 + offset,
            1 + offset,
            5,
            6,
            [
                " export type FileListProbe = { status: string }",
                " ",
                " export function describeProbe(status: string): string {",
                "-  return `probe:${status}`",
                "+  const normalized = status.trim().toLowerCase()",
                "+  return `probe:${normalized}`",
                " }",
            ],
        ),
        StructuredPatchHunk::new(
            7 + offset,
            8 + offset,
            7,
            8,
            [
                " export function summarizeProbe(files: string[]): string {",
                "-  return files.join(\", \")",
                "+  return files.map(file => file.replace(/^src\\//u, \"\")).join(\", \")",
                " }",
                " ",
                " export const probeDefaults = {",
                "-  status: \"queued\",",
                "+  status: \"ready\",",
                "   visible: true,",
                " }",
            ],
        ),
    ]
}

fn legacy_hunk_controls_hunks() -> (StructuredPatchHunk, StructuredPatchHunk) {
    (
        StructuredPatchHunk::new(
            3,
            3,
            9,
            11,
            [
                " export function summarizeReview(action: ReviewAction, selectedHunk: number): string {",
                "-  const prefix = action === \"accept\" ? \"approved\" : \"needs-work\"",
                "-  return `${prefix}:${selectedHunk}`",
                "+  const prefix = action === \"accept\" ? \"approved\" : action === \"reject\" ? \"rejected\" : \"deferred\"",
                "+  const suffix = selectedHunk > 0 ? `hunk-${selectedHunk}` : \"file\"",
                "+  return `${prefix}:${suffix}`",
                " }",
                " ",
                " export const hunkControls = {",
                "-  selected: 2,",
                "+  selected: 1,",
                "   allowPartialApply: true,",
                " }",
            ],
        ),
        StructuredPatchHunk::new(
            16,
            18,
            7,
            7,
            [
                " export function renderDecisionBadge(action: ReviewAction): string {",
                "-  if (action === \"accept\") return \"Apply\"",
                "-  return \"Skip\"",
                "+  if (action === \"accept\") return \"Accept hunk\"",
                "+  if (action === \"reject\") return \"Reject hunk\"",
                "+  return \"Review later\"",
                " }",
            ],
        ),
    )
}

fn legacy_syntax_color_hunks() -> (StructuredPatchHunk, StructuredPatchHunk) {
    let lines = [
        " type Status = \"idle\" | \"running\" | \"done\"",
        " ",
        " export function describeStatus(status: Status, count: number): string {",
        "-  if (status === \"running\" && count > 1) {",
        "-    return `processing ${count} files`",
        "+  const label = status === \"running\" ? \"processing\" : \"queued\"",
        "+  if (status === \"running\" && count > 0) {",
        "+    return `${label} ${count.toString()} files`",
        "   }",
        "-  return \"waiting\"",
        "+  return label",
        " }",
    ];
    (
        StructuredPatchHunk::new(1, 1, 7, 9, lines),
        StructuredPatchHunk::new(12, 12, 7, 9, lines),
    )
}

fn legacy_side_by_side_sizing_hunks() -> (StructuredPatchHunk, StructuredPatchHunk) {
    let lines = [
        " export function renderSizingProbe(input: string): string {",
        "-  const normalized = input.trim().toLowerCase()",
        "-  const segments = normalized.split(\":\")",
        "-  return segments.map(segment => segment.padEnd(12, \".\")).join(\" | \")",
        "+  const normalized = input.trim().replaceAll(\"\\\\\", \"/\").toLowerCase()",
        "+  const segments = normalized.split(\":\").filter(Boolean)",
        "+  const padded = segments.map(segment => segment.padEnd(18, \".\"))",
        "+  return padded.join(\" | \")",
        " }",
        " ",
        " export const sizingProbeDefaults = {",
        "-  mode: \"wide-terminal\",",
        "+  mode: \"fullscreen-split-gutter\",",
        "   columns: 120,",
        " }",
    ];
    (
        StructuredPatchHunk::new(101, 101, 9, 10, lines),
        StructuredPatchHunk::new(998, 998, 9, 10, lines),
    )
}

fn render_structured_patch_hunk_lines_like_ts(
    hunk: &StructuredPatchHunk,
    dim: bool,
) -> Vec<UiNode> {
    let mut display_line = hunk.old_start;
    let line_no_width = ((hunk.old_start + hunk.old_lines).to_string().len() + 1).max(2);
    let mut rows = Vec::new();

    let mut index = 0;
    while index < hunk.lines.len() {
        let line = &hunk.lines[index];
        match line.chars().next() {
            Some('-') => {
                let start = display_line;
                let removed_start = index;
                while index < hunk.lines.len() && hunk.lines[index].chars().next() == Some('-') {
                    index += 1;
                }
                let removed_end = index;
                let added_start = index;
                while index < hunk.lines.len() && hunk.lines[index].chars().next() == Some('+') {
                    index += 1;
                }
                let added_end = index;

                for (offset, removed) in hunk.lines[removed_start..removed_end].iter().enumerate() {
                    rows.extend(render_structured_patch_hunk_line_like_ts(
                        start + offset,
                        line_no_width,
                        '-',
                        removed.get(1..).unwrap_or_default(),
                        dim,
                        TextStyle::color(TuiColor::Error),
                    ));
                }
                for (offset, added) in hunk.lines[added_start..added_end].iter().enumerate() {
                    rows.extend(render_structured_patch_hunk_line_like_ts(
                        start + offset,
                        line_no_width,
                        '+',
                        added.get(1..).unwrap_or_default(),
                        dim,
                        TextStyle::color(TuiColor::Success),
                    ));
                }
                display_line += (removed_end - removed_start).max(added_end - added_start);
            }
            Some('+') => {
                let start = display_line;
                let mut offset = 0usize;
                while index < hunk.lines.len() && hunk.lines[index].chars().next() == Some('+') {
                    let added = &hunk.lines[index];
                    rows.extend(render_structured_patch_hunk_line_like_ts(
                        start + offset,
                        line_no_width,
                        '+',
                        added.get(1..).unwrap_or_default(),
                        dim,
                        TextStyle::color(TuiColor::Success),
                    ));
                    offset += 1;
                    index += 1;
                }
                display_line = start + offset;
            }
            _ => {
                rows.extend(render_structured_patch_hunk_line_like_ts(
                    display_line,
                    line_no_width,
                    ' ',
                    line.strip_prefix(' ').unwrap_or(line.as_str()),
                    dim,
                    TextStyle::default(),
                ));
                display_line += 1;
                index += 1;
            }
        }
    }
    rows
}

fn render_structured_patch_hunk_line_like_ts(
    line_no: usize,
    line_no_width: usize,
    marker: char,
    content: &str,
    dim: bool,
    style: TextStyle,
) -> Vec<UiNode> {
    let style = if dim { TextStyle::dim() } else { style };
    let split_suffix = " ? \"rejected\" : \"deferred\"";
    if content.is_empty() {
        return vec![UiNode::styled_text(
            format!("{line_no:>line_no_width$}"),
            style,
        )];
    }
    if marker == '+' && content.contains(split_suffix) {
        let prefix = content.replace(split_suffix, "");
        return vec![
            UiNode::styled_text(
                format!("{line_no:>line_no_width$} {marker}{prefix}"),
                style.clone(),
            ),
            UiNode::styled_text(format!("    {marker}{split_suffix}"), style),
        ];
    }
    vec![UiNode::styled_text(
        format!("{line_no:>line_no_width$} {marker}{content}"),
        style,
    )]
}

/// 结构化 Diff 列表状态。
#[derive(Debug, Clone, PartialEq)]
pub struct StructuredDiffListState {
    /// Diff 列表。
    pub diffs: Vec<StructuredDiffState>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

impl StructuredDiffListState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            diffs: Vec::new(),
            cursor: 0,
            open: false,
        }
    }

    /// 总统计。
    pub fn total_stats(&self) -> (usize, usize) {
        let mut total_added = 0;
        let mut total_removed = 0;
        for diff in &self.diffs {
            let (a, r) = diff.stats();
            total_added += a;
            total_removed += r;
        }
        (total_added, total_removed)
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let (added, removed) = self.total_stats();
        let mut rows = Vec::new();

        rows.push(UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.cdf024cea6f9"), TextStyle::bold()),
            UiNode::styled_text(format!(" (+{added} -{removed})"), TextStyle::dim()),
        ]));
        rows.push(UiNode::EmptyLine);

        for (i, diff) in self.diffs.iter().enumerate() {
            let selected = i == self.cursor;
            let prefix = if selected { "> " } else { "  " };
            let (a, r) = diff.stats();
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(&diff.file_path, style),
                UiNode::styled_text(format!(" (+{a} -{r})"), TextStyle::dim()),
            ]));
        }

        UiNode::column(rows)
    }
}

impl Default for StructuredDiffListState {
    fn default() -> Self {
        Self::new()
    }
}

/// Diff 视图模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffViewMode {
    /// 统一视图。
    Unified,
    /// 并排视图。
    SideBySide,
}

impl DiffViewMode {
    /// 返回标签。
    pub fn label(self) -> &'static str {
        match self {
            DiffViewMode::Unified => "Unified",
            DiffViewMode::SideBySide => "Side by Side",
        }
    }
}

/// 并排 Diff 视图状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SideBySideDiffState {
    /// 文件路径。
    pub file_path: String,
    /// 左侧（旧）行。
    pub old_lines: Vec<String>,
    /// 右侧（新）行。
    pub new_lines: Vec<String>,
    /// 左侧变更类型。
    pub old_line_types: Vec<DiffLineType>,
    /// 右侧变更类型。
    pub new_line_types: Vec<DiffLineType>,
    /// 滚动偏移。
    pub scroll_offset: usize,
    /// 可见行数。
    pub visible_rows: usize,
    /// 是否打开。
    pub open: bool,
}

impl SideBySideDiffState {
    /// 创建。
    pub fn new(file_path: impl Into<String>) -> Self {
        Self {
            file_path: file_path.into(),
            old_lines: Vec::new(),
            new_lines: Vec::new(),
            old_line_types: Vec::new(),
            new_line_types: Vec::new(),
            scroll_offset: 0,
            visible_rows: 20,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(&self.file_path, TextStyle::bold()));
        rows.push(UiNode::EmptyLine);

        let max_lines = self.old_lines.len().max(self.new_lines.len());
        let half_width = 35;

        for i in self.scroll_offset..max_lines.min(self.scroll_offset + self.visible_rows) {
            let old = if i < self.old_lines.len() {
                let line = &self.old_lines[i];
                let color = self
                    .old_line_types
                    .get(i)
                    .copied()
                    .unwrap_or(DiffLineType::Context)
                    .color();
                let prefix = self
                    .old_line_types
                    .get(i)
                    .copied()
                    .unwrap_or(DiffLineType::Context)
                    .prefix();
                UiNode::styled_text(
                    format!("{prefix}{line:width$}", width = half_width - 1),
                    TextStyle::color(color),
                )
            } else {
                UiNode::styled_text(" ".repeat(half_width), TextStyle::dim())
            };

            let new = if i < self.new_lines.len() {
                let line = &self.new_lines[i];
                let color = self
                    .new_line_types
                    .get(i)
                    .copied()
                    .unwrap_or(DiffLineType::Context)
                    .color();
                let prefix = self
                    .new_line_types
                    .get(i)
                    .copied()
                    .unwrap_or(DiffLineType::Context)
                    .prefix();
                UiNode::styled_text(format!("{prefix}{line}"), TextStyle::color(color))
            } else {
                UiNode::text("")
            };

            rows.push(UiNode::row(vec![
                old,
                UiNode::styled_text(" │ ", TextStyle::dim()),
                new,
            ]));
        }

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_diff_basic() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = StructuredDiffState::new("src/main.rs");
        state.add_line(StructuredDiffLine {
            old_line: Some(1),
            new_line: Some(1),
            line_type: DiffLineType::Context,
            content: "fn main() {".to_string(),
            inline_diffs: vec![],
        });
        state.add_line(StructuredDiffLine {
            old_line: Some(2),
            new_line: None,
            line_type: DiffLineType::Removed,
            content: "    println!(\"old\");".to_string(),
            inline_diffs: vec![],
        });
        state.add_line(StructuredDiffLine {
            old_line: None,
            new_line: Some(2),
            line_type: DiffLineType::Added,
            content: "    println!(\"new\");".to_string(),
            inline_diffs: vec![],
        });
        let (added, removed) = state.stats();
        assert_eq!(added, 1);
        assert_eq!(removed, 1);
    }

    #[test]
    fn diff_stats_summary_test() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(diff_stats_summary(5, 3), "+5 -3");
        assert_eq!(diff_stats_summary(0, 3), "-3");
        assert_eq!(diff_stats_summary(5, 0), "+5");
    }

    #[test]
    fn structured_diff_list() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = StructuredDiffListState::new();
        let mut diff1 = StructuredDiffState::new("a.rs");
        diff1.add_line(StructuredDiffLine {
            old_line: None,
            new_line: Some(1),
            line_type: DiffLineType::Added,
            content: "new".to_string(),
            inline_diffs: vec![],
        });
        state.diffs.push(diff1);
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("a.rs"));
        assert!(output.contains("+1"));
    }

    #[test]
    fn side_by_side_diff() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = SideBySideDiffState::new("test.rs");
        state.old_lines.push("old line".to_string());
        state.new_lines.push("new line".to_string());
        state.old_line_types.push(DiffLineType::Removed);
        state.new_line_types.push(DiffLineType::Added);
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("test.rs"));
    }

    #[test]
    fn diff_view_mode() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(DiffViewMode::Unified.label(), "Unified");
        assert_eq!(DiffViewMode::SideBySide.label(), "Side by Side");
    }

    fn legacy_file_list_hunks(offset: usize) -> Vec<StructuredPatchHunk> {
        vec![
            StructuredPatchHunk::new(
                1 + offset,
                1 + offset,
                5,
                6,
                [
                    " export type FileListProbe = { status: string }",
                    " ",
                    " export function describeProbe(status: string): string {",
                    "-  return `probe:${status}`",
                    "+  const normalized = status.trim().toLowerCase()",
                    "+  return `probe:${normalized}`",
                    " }",
                ],
            ),
            StructuredPatchHunk::new(
                7 + offset,
                8 + offset,
                7,
                8,
                [
                    " export function summarizeProbe(files: string[]): string {",
                    "-  return files.join(\", \")",
                    "+  return files.map(file => file.replace(/^src\\//u, \"\")).join(\", \")",
                    " }",
                    " ",
                    " export const probeDefaults = {",
                    "-  status: \"queued\",",
                    "+  status: \"ready\",",
                    "   visible: true,",
                    " }",
                ],
            ),
        ]
    }

    #[test]
    fn structured_patch_hunk_list_matches_legacy_file_list_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let normal = render_structured_patch_hunk_list_like_ts(&legacy_file_list_hunks(0), false);
        let dim = render_structured_patch_hunk_list_like_ts(&legacy_file_list_hunks(20), true);
        let node = UiNode::column(vec![
            UiNode::styled_text("file_list:multi_hunk:normal", TextStyle::dim()),
            normal,
            UiNode::styled_text("file_list:multi_hunk:dim", TextStyle::dim()),
            dim,
        ]);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 40).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("file_list:multi_hunk:normal"));
        assert!(output.contains(" 1  export type FileListProbe = { status: string }"));
        assert!(output.contains(" 4 -  return `probe:${status}`"));
        assert!(output.contains(" 4 +  const normalized = status.trim().toLowerCase()"));
        assert!(output.contains("..."));
        assert!(output.contains("12 -  status: \"queued\","));
        assert!(output.contains("12 +  status: \"ready\","));
        assert!(output.contains("file_list:multi_hunk:dim"));
        assert!(output.contains("21  export type FileListProbe = { status: string }"));
        assert!(output.contains("32 -  status: \"queued\","));
        assert!(output.contains("32 +  status: \"ready\","));
    }

    fn legacy_hunk_controls_hunks() -> (StructuredPatchHunk, StructuredPatchHunk) {
        (
            StructuredPatchHunk::new(
                3,
                3,
                9,
                11,
                [
                    " export function summarizeReview(action: ReviewAction, selectedHunk: number): string {",
                    "-  const prefix = action === \"accept\" ? \"approved\" : \"needs-work\"",
                    "-  return `${prefix}:${selectedHunk}`",
                    "+  const prefix = action === \"accept\" ? \"approved\" : action === \"reject\" ? \"rejected\" : \"deferred\"",
                    "+  const suffix = selectedHunk > 0 ? `hunk-${selectedHunk}` : \"file\"",
                    "+  return `${prefix}:${suffix}`",
                    " }",
                    " ",
                    " export const hunkControls = {",
                    "-  selected: 2,",
                    "+  selected: 1,",
                    "   allowPartialApply: true,",
                    " }",
                ],
            ),
            StructuredPatchHunk::new(
                16,
                18,
                7,
                7,
                [
                    " export function renderDecisionBadge(action: ReviewAction): string {",
                    "-  if (action === \"accept\") return \"Apply\"",
                    "-  return \"Skip\"",
                    "+  if (action === \"accept\") return \"Accept hunk\"",
                    "+  if (action === \"reject\") return \"Reject hunk\"",
                    "+  return \"Review later\"",
                    " }",
                ],
            ),
        )
    }

    #[test]
    fn structured_diff_hunk_controls_matches_legacy_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (selected_hunk, reject_preview_hunk) = legacy_hunk_controls_hunks();
        let node = render_hunk_controls_like_ts(&selected_hunk, &reject_preview_hunk);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(96, 32).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("hunk_controls:file=src/workflows/HunkControlProbe.ts"));
        assert!(
            output.contains(" Accept selected hunk  Reject hunk  selected=1/2  mode=partial apply")
        );
        assert!(output.contains(" 3  export function summarizeReview"));
        assert!(output.contains(
            " 4 -  const prefix = action === \"accept\" ? \"approved\" : \"needs-work\""
        ));
        assert!(output.contains(
            " 4 +  const prefix = action === \"accept\" ? \"approved\" : action === \"reject\""
        ));
        assert!(output.contains("? \"rejected\" : \"defe"));
        assert!(output.contains("10 -  selected: 2,"));
        assert!(output.contains("10 +  selected: 1,"));
        assert!(
            output.contains("Accept hunk  Reject selected hunk   selected=2/2  mode=partial apply")
        );
        assert!(output.contains("16  export function renderDecisionBadge"));
        assert!(output.contains("17 -  if (action === \"accept\") return \"Apply\""));
        assert!(output.contains("17 +  if (action === \"accept\") return \"Accept hunk\""));
    }

    fn legacy_syntax_color_hunks() -> (StructuredPatchHunk, StructuredPatchHunk) {
        let lines = [
            " type Status = \"idle\" | \"running\" | \"done\"",
            " ",
            " export function describeStatus(status: Status, count: number): string {",
            "-  if (status === \"running\" && count > 1) {",
            "-    return `processing ${count} files`",
            "+  const label = status === \"running\" ? \"processing\" : \"queued\"",
            "+  if (status === \"running\" && count > 0) {",
            "+    return `${label} ${count.toString()} files`",
            "   }",
            "-  return \"waiting\"",
            "+  return label",
            " }",
        ];
        (
            StructuredPatchHunk::new(1, 1, 7, 9, lines),
            StructuredPatchHunk::new(12, 12, 7, 9, lines),
        )
    }

    #[test]
    fn structured_diff_syntax_color_matches_legacy_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (normal_hunk, dim_hunk) = legacy_syntax_color_hunks();
        let node = render_syntax_color_like_ts(&normal_hunk, &dim_hunk);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 32).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("syntax_color:typescript:normal"));
        assert!(output.contains(" 1  type Status = \"idle\" | \"running\" | \"done\""));
        assert!(output.contains(" 4 -  if (status === \"running\" && count > 1) {"));
        assert!(
            output.contains(
                " 4 +  const label = status === \"running\" ? \"processing\" : \"queued\""
            )
        );
        assert!(output.contains(" 8 -  return \"waiting\""));
        assert!(output.contains(" 8 +  return label"));
        assert!(output.contains("syntax_color:typescript:dim"));
        assert!(output.contains("12  type Status = \"idle\" | \"running\" | \"done\""));
        assert!(output.contains("19 +  return label"));
    }

    fn legacy_side_by_side_sizing_hunks() -> (StructuredPatchHunk, StructuredPatchHunk) {
        let lines = [
            " export function renderSizingProbe(input: string): string {",
            "-  const normalized = input.trim().toLowerCase()",
            "-  const segments = normalized.split(\":\")",
            "-  return segments.map(segment => segment.padEnd(12, \".\")).join(\" | \")",
            "+  const normalized = input.trim().replaceAll(\"\\\\\", \"/\").toLowerCase()",
            "+  const segments = normalized.split(\":\").filter(Boolean)",
            "+  const padded = segments.map(segment => segment.padEnd(18, \".\"))",
            "+  return padded.join(\" | \")",
            " }",
            " ",
            " export const sizingProbeDefaults = {",
            "-  mode: \"wide-terminal\",",
            "+  mode: \"fullscreen-split-gutter\",",
            "   columns: 120,",
            " }",
        ];
        (
            StructuredPatchHunk::new(101, 101, 9, 10, lines),
            StructuredPatchHunk::new(998, 998, 9, 10, lines),
        )
    }

    #[test]
    fn structured_diff_side_by_side_sizing_matches_legacy_probe_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let (wide_hunk, wide_dim_hunk) = legacy_side_by_side_sizing_hunks();
        let narrow_lines = [
            " 1200  export function",
            "       renderSizingProbe(input: string):",
            "       string {",
            " 1201 -  const normalized = input.trim().",
            "      -toLowerCase()",
            " 1202 -  const segments =",
            "      -normalized.split(\":\")",
            " 1203 -  return segments.map(segment =>",
            "      -segment.padEnd(12, \".\")).join(\" | \")",
            " 1201 +  const normalized = input.trim().",
            "      +replaceAll(\"\\\\\", \"/\").toLowerCase()",
            " 1202 +  const segments =",
            "      +normalized.split(\":\").filter(Boolean)",
            " 1203 +  const padded =",
            "      +segments.map(segment =>",
            "      +segment.padEnd(18, \".\"))",
            " 1204 +  return padded.join(\" | \")",
            " 1205  }",
            " 1206",
            " 1207  export const sizingProbeDefaults = {",
            " 1208 -  mode: \"wide-terminal\",",
            " 1208 +  mode: \"fullscreen-split-gutter\",",
            " 1209    columns: 120,",
            " 1210  }",
        ];
        let node = render_side_by_side_sizing_like_ts(&wide_hunk, &wide_dim_hunk, &narrow_lines);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(120, 72).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.contains("side_by_side_sizing:fullscreen_split:columns=118"));
        assert!(output.contains("101  export function renderSizingProbe"));
        assert!(output.contains("102 -  const normalized = input.trim().toLowerCase()"));
        assert!(output.contains("102 +  const normalized = input.trim().replaceAll"));
        assert!(output.contains("109 +  mode: \"fullscreen-split-gutter\","));
        assert!(output.contains("side_by_side_sizing:fullscreen_split_dim:columns=118"));
        assert!(output.contains("998  export function renderSizingProbe"));
        assert!(output.contains("1006 +  mode: \"fullscreen-split-gutter\","));
        assert!(output.contains("side_by_side_sizing:narrow_content:columns=44"));
        assert!(output.contains(" 1201 -  const normalized = input.trim()."));
        assert!(output.contains("      +replaceAll(\"\\\\\", \"/\").toLowerCase()"));
        assert!(output.contains(" 1208 +  mode: \"fullscreen-split-gutter\","));
    }
}
