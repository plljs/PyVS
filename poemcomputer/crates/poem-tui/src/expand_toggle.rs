//! 展开/折叠和全屏切换。
//!
//! 提供内容块的展开/折叠和全屏显示功能。

use crate::{TextStyle, TuiColor, UiNode};

/// 可展开内容块。
#[derive(Debug, Clone, PartialEq)]
pub struct ExpandableContent {
    /// 内容 ID。
    pub id: String,
    /// 标题（折叠时显示）。
    pub title: String,
    /// 内容行。
    pub lines: Vec<String>,
    /// 是否展开。
    pub expanded: bool,
    /// 折叠时显示的行数。
    pub collapsed_lines: usize,
    /// 内容类型（用于图标）。
    pub content_type: ExpandableType,
}

/// 可展开内容类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpandableType {
    /// 思考内容。
    Thinking,
    /// 代码块。
    Code,
    /// 工具输出。
    ToolOutput,
    /// 搜索结果。
    SearchResults,
    /// 通用内容。
    Generic,
}

impl ExpandableType {
    pub fn icon(self) -> &'static str {
        match self {
            ExpandableType::Thinking => "∴",
            ExpandableType::Code => "⟨⟩",
            ExpandableType::ToolOutput => "▸",
            ExpandableType::SearchResults => "🔍",
            ExpandableType::Generic => "…",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExpandableType::Thinking => "Thinking",
            ExpandableType::Code => "Code",
            ExpandableType::ToolOutput => "Output",
            ExpandableType::SearchResults => "Results",
            ExpandableType::Generic => "Content",
        }
    }
}

impl ExpandableContent {
    /// 创建可展开内容。
    pub fn new(
        id: impl Into<String>,
        title: impl Into<String>,
        content: impl Into<String>,
        content_type: ExpandableType,
    ) -> Self {
        let content_str = content.into();
        Self {
            id: id.into(),
            title: title.into(),
            lines: content_str.lines().map(|s| s.to_string()).collect(),
            expanded: false,
            collapsed_lines: 3,
            content_type,
        }
    }

    /// 设置折叠行数。
    pub fn with_collapsed_lines(mut self, lines: usize) -> Self {
        self.collapsed_lines = lines;
        self
    }

    /// 切换展开状态。
    pub fn toggle(&mut self) {
        self.expanded = !self.expanded;
    }

    /// 展开。
    pub fn expand(&mut self) {
        self.expanded = true;
    }

    /// 折叠。
    pub fn collapse(&mut self) {
        self.expanded = false;
    }

    /// 总行数。
    pub fn total_lines(&self) -> usize {
        self.lines.len()
    }

    /// 隐藏的行数。
    pub fn hidden_lines(&self) -> usize {
        if self.expanded {
            0
        } else {
            self.lines.len().saturating_sub(self.collapsed_lines)
        }
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        let mut rows = Vec::new();

        let toggle = if self.expanded { "▼" } else { "▶" };
        let hidden = self.hidden_lines();

        // 标题行
        let title_text = if hidden > 0 {
            format!(
                "{} {} {} ({} lines, {} hidden)",
                toggle,
                self.content_type.icon(),
                self.title,
                self.total_lines(),
                hidden,
            )
        } else {
            format!(
                "{} {} {} ({} lines)",
                toggle,
                self.content_type.icon(),
                self.title,
                self.total_lines(),
            )
        };

        rows.push(UiNode::styled_text(title_text, TextStyle::bold()));

        // 内容
        let display_count = if self.expanded {
            self.lines.len()
        } else {
            self.collapsed_lines.min(self.lines.len())
        };

        for line in self.lines.iter().take(display_count) {
            rows.push(UiNode::text(line));
        }

        // 折叠提示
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

/// 全屏状态。
#[derive(Debug, Clone, PartialEq)]
pub struct FullscreenState {
    /// 是否全屏。
    pub active: bool,
    /// 全屏内容 ID。
    pub content_id: Option<String>,
    /// 滚动位置。
    pub scroll_offset: usize,
    /// 内容总行数。
    pub total_lines: usize,
    /// 可见行数。
    pub visible_rows: usize,
}

impl FullscreenState {
    /// 创建全屏状态。
    pub fn new() -> Self {
        Self {
            active: false,
            content_id: None,
            scroll_offset: 0,
            total_lines: 0,
            visible_rows: 24,
        }
    }

    /// 进入全屏。
    pub fn enter(&mut self, content_id: impl Into<String>, total_lines: usize) {
        self.active = true;
        self.content_id = Some(content_id.into());
        self.scroll_offset = 0;
        self.total_lines = total_lines;
    }

    /// 退出全屏。
    pub fn exit(&mut self) {
        self.active = false;
        self.content_id = None;
        self.scroll_offset = 0;
    }

    /// 切换全屏。
    pub fn toggle(&mut self, content_id: impl Into<String>, total_lines: usize) {
        if self.active {
            self.exit();
        } else {
            self.enter(content_id, total_lines);
        }
    }

    /// 向上滚动。
    pub fn scroll_up(&mut self, lines: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(lines);
    }

    /// 向下滚动。
    pub fn scroll_down(&mut self, lines: usize) {
        let max_offset = self.total_lines.saturating_sub(self.visible_rows);
        self.scroll_offset = (self.scroll_offset + lines).min(max_offset);
    }

    /// 滚动到顶部。
    pub fn scroll_to_top(&mut self) {
        self.scroll_offset = 0;
    }

    /// 滚动到底部。
    pub fn scroll_to_bottom(&mut self) {
        self.scroll_offset = self.total_lines.saturating_sub(self.visible_rows);
    }

    /// 可见行范围。
    pub fn visible_range(&self) -> (usize, usize) {
        let start = self.scroll_offset;
        let end = (start + self.visible_rows).min(self.total_lines);
        (start, end)
    }

    /// 渲染全屏框架。
    pub fn render_frame(&self, content: UiNode) -> UiNode {
        if !self.active {
            return content;
        }

        let (start, end) = self.visible_range();
        UiNode::column(vec![
            UiNode::row(vec![
                UiNode::styled_text(poem_i18n::t("tui.text.29f327e5c1b0"), TextStyle::bold()),
                UiNode::styled_text(
                    poem_i18n::t_with_params(
                        "tui.text.ac6fdc04c4b3",
                        &[
                            ("p0", &format!("{}", start + 1)),
                            ("p1", &format!("{}", end)),
                            ("p2", &format!("{}", self.total_lines)),
                        ],
                    ),
                    TextStyle::dim(),
                ),
                UiNode::styled_text(poem_i18n::t("tui.text.e5883f2a0fda"), TextStyle::dim()),
            ]),
            UiNode::EmptyLine,
            content,
        ])
    }
}

impl Default for FullscreenState {
    fn default() -> Self {
        Self::new()
    }
}

/// 处理 Ctrl+O 展开/全屏切换。
pub fn handle_expand_key(
    expandables: &mut [ExpandableContent],
    fullscreen: &mut FullscreenState,
    focused_id: Option<&str>,
) {
    // 如果在全屏模式，退出
    if fullscreen.active {
        fullscreen.exit();
        return;
    }

    // 如果有聚焦的可展开内容，切换它
    if let Some(id) = focused_id
        && let Some(item) = expandables.iter_mut().find(|e| e.id == id)
    {
        item.toggle();
        return;
    }

    // 否则展开第一个折叠的内容
    if let Some(item) = expandables.iter_mut().find(|e| !e.expanded) {
        item.expand();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expandable_content_basic() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = ExpandableContent::new(
            "t1",
            "Thinking",
            "line1\nline2\nline3\nline4\nline5",
            ExpandableType::Thinking,
        );
        assert_eq!(content.total_lines(), 5);
        assert!(!content.expanded);
        assert_eq!(content.hidden_lines(), 2); // 5 - 3 collapsed
    }

    #[test]
    fn expandable_content_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut content = ExpandableContent::new("t1", "Test", "a\nb\nc", ExpandableType::Code);
        assert!(!content.expanded);
        content.toggle();
        assert!(content.expanded);
        assert_eq!(content.hidden_lines(), 0);
        content.toggle();
        assert!(!content.expanded);
    }

    #[test]
    fn expandable_content_render_collapsed() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = ExpandableContent::new(
            "t1",
            "Thinking",
            "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8",
            ExpandableType::Thinking,
        )
        .with_collapsed_lines(2);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&content.render());
        assert!(output.contains("Thinking"));
        assert!(output.contains("8 lines"));
        assert!(output.contains("6 hidden"));
        assert!(output.contains("Ctrl+O"));
    }

    #[test]
    fn expandable_content_render_expanded() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut content =
            ExpandableContent::new("t1", "Code", "line1\nline2\nline3", ExpandableType::Code);
        content.expand();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&content.render());
        assert!(output.contains("line1"));
        assert!(output.contains("line2"));
        assert!(output.contains("line3"));
        assert!(!output.contains("Ctrl+O"));
    }

    #[test]
    fn expandable_type_icons() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(ExpandableType::Thinking.icon(), "∴");
        assert_eq!(ExpandableType::Code.icon(), "⟨⟩");
        assert_eq!(ExpandableType::ToolOutput.icon(), "▸");
    }

    #[test]
    fn fullscreen_state_basic() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = FullscreenState::new();
        assert!(!state.active);
        state.enter("content1", 100);
        assert!(state.active);
        assert_eq!(state.total_lines, 100);
        state.exit();
        assert!(!state.active);
    }

    #[test]
    fn fullscreen_state_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = FullscreenState::new();
        state.toggle("c1", 50);
        assert!(state.active);
        state.toggle("c1", 50);
        assert!(!state.active);
    }

    #[test]
    fn fullscreen_state_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = FullscreenState::new();
        state.enter("c1", 100);
        state.visible_rows = 10;

        state.scroll_down(5);
        assert_eq!(state.scroll_offset, 5);
        state.scroll_down(90);
        assert_eq!(state.scroll_offset, 90); // capped at 100-10
        state.scroll_up(50);
        assert_eq!(state.scroll_offset, 40);
        state.scroll_to_top();
        assert_eq!(state.scroll_offset, 0);
        state.scroll_to_bottom();
        assert_eq!(state.scroll_offset, 90);
    }

    #[test]
    fn fullscreen_visible_range() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = FullscreenState::new();
        state.enter("c1", 100);
        state.visible_rows = 10;
        state.scroll_offset = 20;
        let (start, end) = state.visible_range();
        assert_eq!(start, 20);
        assert_eq!(end, 30);
    }

    #[test]
    fn fullscreen_render_frame() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = FullscreenState::new();
        state.enter("c1", 50);
        state.visible_rows = 24;
        let content = UiNode::text("test content");
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_frame(content));
        assert!(output.contains("Fullscreen"));
        assert!(output.contains("1-24 of 50"));
    }

    #[test]
    fn handle_expand_key_exit_fullscreen() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut expandables = vec![];
        let mut fullscreen = FullscreenState::new();
        fullscreen.active = true;
        handle_expand_key(&mut expandables, &mut fullscreen, None);
        assert!(!fullscreen.active);
    }

    #[test]
    fn handle_expand_key_toggle_focused() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut expandables = vec![
            ExpandableContent::new("a", "A", "content", ExpandableType::Code),
            ExpandableContent::new("b", "B", "content", ExpandableType::Thinking),
        ];
        let mut fullscreen = FullscreenState::new();
        handle_expand_key(&mut expandables, &mut fullscreen, Some("b"));
        assert!(expandables[1].expanded);
        assert!(!expandables[0].expanded);
    }

    #[test]
    fn handle_expand_key_expand_first() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut expandables = vec![
            ExpandableContent::new("a", "A", "content", ExpandableType::Code),
            ExpandableContent::new("b", "B", "content", ExpandableType::Thinking),
        ];
        let mut fullscreen = FullscreenState::new();
        handle_expand_key(&mut expandables, &mut fullscreen, None);
        assert!(expandables[0].expanded);
        assert!(!expandables[1].expanded);
    }
}
