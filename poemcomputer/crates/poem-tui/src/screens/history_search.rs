//! 历史搜索屏幕。
//!
//! 本模块对齐 TS 历史搜索，提供会话历史搜索功能。

use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode, pane};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 历史条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// 会话 ID。
    pub session_id: String,
    /// 首条消息预览。
    pub preview: String,
    /// 时间标签。
    pub time_label: String,
    /// 消息数。
    pub message_count: usize,
    /// 项目路径（可选）。
    pub project_path: Option<String>,
}

impl HistoryEntry {
    /// 创建历史条目。
    pub fn new(
        session_id: impl Into<String>,
        preview: impl Into<String>,
        time_label: impl Into<String>,
        message_count: usize,
    ) -> Self {
        Self {
            session_id: session_id.into(),
            preview: preview.into(),
            time_label: time_label.into(),
            message_count,
            project_path: None,
        }
    }

    /// 设置项目路径。
    pub fn with_project(mut self, path: impl Into<String>) -> Self {
        self.project_path = Some(path.into());
        self
    }
}

/// 历史搜索屏幕状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySearchState {
    /// 搜索查询。
    pub query: String,
    /// 光标位置。
    pub cursor: usize,
    /// 搜索结果。
    pub results: Vec<HistoryEntry>,
    /// 选中的结果索引。
    pub selected: usize,
    /// 所有历史条目（未过滤）。
    all_entries: Vec<HistoryEntry>,
    /// 是否已取消。
    pub cancelled: bool,
    /// 是否已选择。
    pub chosen: bool,
}

impl HistorySearchState {
    /// 创建历史搜索。
    pub fn new(entries: Vec<HistoryEntry>) -> Self {
        let results = entries.clone();
        Self {
            query: String::new(),
            cursor: 0,
            results,
            selected: 0,
            all_entries: entries,
            cancelled: false,
            chosen: false,
        }
    }

    /// 默认示例数据。
    pub fn default_entries() -> Self {
        Self::new(vec![
            HistoryEntry::new("s1", "你好，帮我写一首诗", "2 hours ago", 12),
            HistoryEntry::new("s2", "解释 Rust 的生命周期", "Yesterday", 8)
                .with_project("~/projects/rust-demo"),
            HistoryEntry::new("s3", "How to use Tauri", "3 days ago", 15),
            HistoryEntry::new("s4", "帮我调试这个 bug", "Last week", 6),
        ])
    }

    /// 输入字符。
    pub fn input_char(&mut self, ch: char) {
        self.query.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
        self.refilter();
    }

    /// 退格。
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            // 找到前一个字符的起始位置
            let prev = self.query[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.query.replace_range(prev..self.cursor, "");
            self.cursor = prev;
            self.refilter();
        }
    }

    /// 重新过滤。
    fn refilter(&mut self) {
        let q = self.query.to_lowercase();
        if q.is_empty() {
            self.results = self.all_entries.clone();
        } else {
            self.results = self
                .all_entries
                .iter()
                .filter(|e| {
                    e.preview.to_lowercase().contains(&q)
                        || e.session_id.to_lowercase().contains(&q)
                        || e.project_path
                            .as_ref()
                            .is_some_and(|p| p.to_lowercase().contains(&q))
                })
                .cloned()
                .collect();
        }
        self.selected = self.selected.min(self.results.len().saturating_sub(1));
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.results.len() {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// 选择当前条目。
    pub fn choose(&mut self) {
        if !self.results.is_empty() {
            self.chosen = true;
        }
    }

    /// 返回选中的会话 ID。
    pub fn chosen_session_id(&self) -> Option<&str> {
        if self.chosen {
            self.results
                .get(self.selected)
                .map(|e| e.session_id.as_str())
        } else {
            None
        }
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &KeyEvent) {
        match event.code {
            KeyCode::Escape => self.cancelled = true,
            KeyCode::Up => self.move_up(),
            KeyCode::Down => self.move_down(),
            KeyCode::Enter => self.choose(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Char(ch) => self.input_char(ch),
            _ => {}
        }
    }

    /// 渲染搜索屏幕。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染搜索屏幕。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::styled_text(
            catalog.t(locale, "tui.history.screen.title"),
            TextStyle::bold(),
        )];
        rows.push(UiNode::EmptyLine);

        // 搜索输入框
        rows.push(UiNode::row(vec![
            UiNode::styled_text(
                catalog.t(locale, "tui.history.screen.search"),
                TextStyle::bold(),
            ),
            UiNode::text(&self.query),
            UiNode::styled_text("█", TextStyle::dim()),
        ]));
        rows.push(UiNode::EmptyLine);

        // 结果列表
        if self.results.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.history.screen.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (i, entry) in self.results.iter().enumerate() {
                let selected = i == self.selected;
                let pointer = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                let project = entry
                    .project_path
                    .as_deref()
                    .map(|p| format!(" [{p}]"))
                    .unwrap_or_default();
                let count = entry.message_count.to_string();
                let message_count = catalog.t_with_params(
                    locale,
                    "tui.history.screen.messages",
                    &[("count", count.as_str())],
                );

                rows.push(UiNode::styled_text(
                    format!(
                        "{pointer}{}{} · {} · {}",
                        &entry.preview, project, message_count, entry.time_label,
                    ),
                    style,
                ));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.history.screen.navigation"),
            TextStyle::dim(),
        ));

        pane(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_search_render() {
        let state = HistorySearchState::default_entries();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("History Search"));
        assert!(output.contains("Search:"));
        assert!(output.contains("12 msgs"));
        assert!(output.contains("你好"));

        let chinese = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(chinese.contains("历史搜索"));
        assert!(chinese.contains("搜索："));
        assert!(chinese.contains("12 条消息"));
        assert!(chinese.contains("你好"));
    }

    #[test]
    fn history_search_filter() {
        let mut state = HistorySearchState::default_entries();
        assert_eq!(state.results.len(), 4);

        state.input_char('R');
        state.input_char('u');
        state.input_char('s');
        state.input_char('t');
        // 应过滤到包含 "Rust" 的条目
        assert!(state.results.len() <= 4);
        assert!(
            state
                .results
                .iter()
                .any(|e| e.preview.contains("Rust") || e.session_id.contains("Rust"))
        );
    }

    #[test]
    fn history_search_navigation() {
        let mut state = HistorySearchState::default_entries();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn history_search_choose() {
        let mut state = HistorySearchState::default_entries();
        state.choose();
        assert!(state.chosen);
        assert_eq!(state.chosen_session_id(), Some("s1"));
    }

    #[test]
    fn history_search_cancel() {
        let mut state = HistorySearchState::default_entries();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }

    #[test]
    fn history_search_backspace() {
        let mut state = HistorySearchState::default_entries();
        state.input_char('a');
        state.input_char('b');
        state.backspace();
        assert_eq!(state.query, "a");
        state.backspace();
        assert_eq!(state.query, "");
    }
}
