//! Diff 对话框和文件列表。
//!
//! 提供 Diff 详情视图、对话框和文件列表。

use crate::{TextStyle, TuiColor, UiNode};

const DIFF_DETAIL_VISIBLE_LINES: usize = 50;

/// Diff 文件条目。
#[derive(Debug, Clone, PartialEq)]
pub struct DiffFileEntry {
    /// 文件路径。
    pub path: String,
    /// 添加行数。
    pub added: usize,
    /// 删除行数。
    pub deleted: usize,
    /// 是否选中。
    pub selected: bool,
}

impl DiffFileEntry {
    /// 创建。
    pub fn new(path: impl Into<String>, added: usize, deleted: usize) -> Self {
        Self {
            path: path.into(),
            added,
            deleted,
            selected: false,
        }
    }
}

/// Diff 文件列表状态。
#[derive(Debug, Clone, PartialEq)]
pub struct DiffFileListState {
    /// 文件列表。
    pub files: Vec<DiffFileEntry>,
    /// 当前选中索引。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

impl DiffFileListState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            files: Vec::new(),
            cursor: 0,
            open: false,
        }
    }

    /// 添加文件。
    pub fn add_file(&mut self, entry: DiffFileEntry) {
        self.files.push(entry);
    }

    /// 总添加行数。
    pub fn total_added(&self) -> usize {
        self.files.iter().map(|f| f.added).sum()
    }

    /// 总删除行数。
    pub fn total_deleted(&self) -> usize {
        self.files.iter().map(|f| f.deleted).sum()
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        rows.push(UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.cdf024cea6f9"), TextStyle::bold()),
            UiNode::styled_text(
                format!(" (+{} -{})", self.total_added(), self.total_deleted()),
                TextStyle::dim(),
            ),
        ]));
        rows.push(UiNode::EmptyLine);

        for (i, file) in self.files.iter().enumerate() {
            let selected = i == self.cursor;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(&file.path, style),
                UiNode::styled_text(
                    format!(" (+{} -{})", file.added, file.deleted),
                    TextStyle::dim(),
                ),
            ]));
        }

        UiNode::column(rows)
    }
}

impl Default for DiffFileListState {
    fn default() -> Self {
        Self::new()
    }
}

/// Diff 详情视图状态。
#[derive(Debug, Clone, PartialEq)]
pub struct DiffDetailState {
    /// 文件路径。
    pub file_path: String,
    /// Diff 内容。
    pub content: String,
    /// 是否打开。
    pub open: bool,
    /// 滚动位置。
    pub scroll: usize,
}

impl DiffDetailState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            file_path: String::new(),
            content: String::new(),
            open: false,
            scroll: 0,
        }
    }

    /// 打开。
    pub fn open(&mut self, path: impl Into<String>, content: impl Into<String>) {
        self.file_path = path.into();
        self.content = content.into();
        self.open = true;
        self.scroll = 0;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        let (added, deleted) = diff_stats(&self.content);
        rows.push(UiNode::row(vec![
            UiNode::styled_text(&self.file_path, TextStyle::bold()),
            UiNode::styled_text(format!(" (+{added} -{deleted})"), TextStyle::dim()),
        ]));
        rows.push(UiNode::EmptyLine);

        let lines: Vec<&str> = self.content.lines().collect();
        let start = self.scroll.min(lines.len());
        let end = (start + DIFF_DETAIL_VISIBLE_LINES).min(lines.len());
        for line in &lines[start..end] {
            rows.push(UiNode::styled_text(*line, diff_line_style(line)));
        }

        if lines.len() > DIFF_DETAIL_VISIBLE_LINES {
            rows.push(UiNode::styled_text(
                format!(
                    "[{}-{}/{} lines]",
                    start.saturating_add(1),
                    end,
                    lines.len()
                ),
                TextStyle::dim(),
            ));
        }

        UiNode::column(rows)
    }
}

impl Default for DiffDetailState {
    fn default() -> Self {
        Self::new()
    }
}

fn diff_stats(content: &str) -> (usize, usize) {
    let mut added = 0;
    let mut deleted = 0;
    for line in content.lines() {
        if line.starts_with('+') && !line.starts_with("+++") {
            added += 1;
        } else if line.starts_with('-') && !line.starts_with("---") {
            deleted += 1;
        }
    }
    (added, deleted)
}

fn diff_line_style(line: &str) -> TextStyle {
    if line.starts_with('+') && !line.starts_with("+++") {
        TextStyle::color(TuiColor::Success)
    } else if line.starts_with('-') && !line.starts_with("---") {
        TextStyle::color(TuiColor::Error)
    } else if line.starts_with("@@") || line.starts_with("+++") || line.starts_with("---") {
        TextStyle::color(TuiColor::AnsiCyan)
    } else if line.starts_with("diff --git ") || line.starts_with("index ") {
        TextStyle::dim()
    } else {
        TextStyle::default()
    }
}

/// Hooks 配置菜单。
#[derive(Debug, Clone, PartialEq)]
pub struct HooksConfigState {
    /// Hook 列表。
    pub hooks: Vec<HookEntry>,
    /// 当前选中。
    pub cursor: usize,
    /// 是否打开。
    pub open: bool,
}

/// Hook 条目。
#[derive(Debug, Clone, PartialEq)]
pub struct HookEntry {
    /// Hook 名称。
    pub name: String,
    /// 事件类型。
    pub event: String,
    /// 匹配器。
    pub matcher: String,
    /// 是否启用。
    pub enabled: bool,
}

impl HookEntry {
    /// 创建。
    pub fn new(
        name: impl Into<String>,
        event: impl Into<String>,
        matcher: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            event: event.into(),
            matcher: matcher.into(),
            enabled: true,
        }
    }
}

impl HooksConfigState {
    /// 创建。
    pub fn new() -> Self {
        Self {
            hooks: Vec::new(),
            cursor: 0,
            open: false,
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.8cadeef5c787"),
            TextStyle::bold(),
        ));
        rows.push(UiNode::EmptyLine);

        if self.hooks.is_empty() {
            rows.push(UiNode::styled_text(
                poem_i18n::t("tui.text.b1ee65d821fa"),
                TextStyle::dim(),
            ));
        } else {
            const VISIBLE_HOOKS: usize = 12;
            let start = self
                .cursor
                .saturating_sub(VISIBLE_HOOKS.saturating_sub(1))
                .min(self.hooks.len().saturating_sub(VISIBLE_HOOKS));
            let end = (start + VISIBLE_HOOKS).min(self.hooks.len());
            for (i, hook) in self.hooks[start..end].iter().enumerate() {
                let i = start + i;
                let selected = i == self.cursor;
                let prefix = if selected { "> " } else { "  " };
                let status = if hook.enabled { "●" } else { "○" };
                let status_color = if hook.enabled {
                    TuiColor::Success
                } else {
                    TuiColor::Dim
                };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                rows.push(UiNode::row(vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(status, TextStyle::color(status_color)),
                    UiNode::styled_text(" ", TextStyle::default()),
                    UiNode::styled_text(&hook.name, style),
                    UiNode::styled_text(format!(" [{}] ", hook.event), TextStyle::dim()),
                ]));
            }
            let selected = &self.hooks[self.cursor.min(self.hooks.len() - 1)];
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                format!("Event: {}  Matcher: {}", selected.event, selected.matcher),
                TextStyle::dim(),
            ));
            if self.hooks.len() > VISIBLE_HOOKS {
                rows.push(UiNode::styled_text(
                    poem_i18n::t_with_params(
                        "tui.text.d2e3e4dc7bda",
                        &[
                            ("p0", &format!("{}", start + 1)),
                            ("p1", &format!("{}", end)),
                            ("p2", &format!("{}", self.hooks.len())),
                        ],
                    ),
                    TextStyle::dim(),
                ));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.f2b44a16a4f2"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

impl Default for HooksConfigState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_file_list() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = DiffFileListState::new();
        state.add_file(DiffFileEntry::new("src/main.rs", 10, 5));
        state.add_file(DiffFileEntry::new("src/lib.rs", 3, 2));
        state.open = true;
        assert_eq!(state.total_added(), 13);
        assert_eq!(state.total_deleted(), 7);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("main.rs"));
        assert!(output.contains("+13"));
    }

    #[test]
    fn diff_detail() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = DiffDetailState::new();
        state.open("test.rs", "+added\n-removed\n@@ context @@");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("test.rs"));
        assert!(output.contains("+added"));
        assert!(output.contains("-removed"));
    }

    #[test]
    fn diff_detail_renders_stats_scroll_range_and_terminal_colors() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = DiffDetailState::new();
        let content = (1..=55)
            .map(|n| {
                if n == 2 {
                    "-removed".to_string()
                } else if n == 3 {
                    "+added".to_string()
                } else if n == 4 {
                    "@@ hunk @@".to_string()
                } else {
                    format!(" context {n}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        state.open("src/测试.rs", content);
        state.scroll = 1;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 60).unwrap(),
            crate::RenderOptions::terminal(),
        );

        let output = renderer.render(&state.render());

        assert!(output.contains("src/测试.rs"));
        assert!(output.contains("(+1 -1)"));
        assert!(output.contains("\x1b["));
        assert!(output.contains("-removed"));
        assert!(output.contains("+added"));
        assert!(output.contains("[2-51/55 lines]"));
    }

    #[test]
    fn hooks_config() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = HooksConfigState::new();
        state
            .hooks
            .push(HookEntry::new("lint", "PreToolUse", "*.rs"));
        state.open = true;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("lint"));
        assert!(output.contains("PreToolUse"));
    }
}
