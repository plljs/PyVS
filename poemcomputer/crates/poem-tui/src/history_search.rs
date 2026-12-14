//! 历史搜索对话框。
//!
//! 提供对话历史搜索功能，支持模糊搜索和预览。

use crate::{TextStyle, TuiColor, UiNode};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// PromptInput footer 中的历史搜索输入。
///
/// 该组件对齐旧 `HistorySearchInput.tsx`：根据匹配状态显示
/// `search prompts:` 或 `no matching prompt:`，后面接单行搜索文本和可见光标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistorySearchInputState {
    /// 当前搜索输入。
    pub value: String,
    /// 当前搜索是否没有匹配项。
    pub history_failed_match: bool,
}

impl HistorySearchInputState {
    /// 创建历史搜索输入状态。
    ///
    /// `value` 是搜索文本；`history_failed_match` 为 true 时显示旧版无匹配文案。
    pub fn new(value: impl Into<String>, history_failed_match: bool) -> Self {
        Self {
            value: value.into(),
            history_failed_match,
        }
    }

    /// 渲染历史搜索输入。
    ///
    /// 返回值是一行 UI，包含弱化的提示文案、一个空格间隔、搜索文本和块状光标。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染历史搜索输入。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let label = if self.history_failed_match {
            catalog.t(locale, "tui.history.input.no_match")
        } else {
            catalog.t(locale, "tui.history.input.search")
        };
        UiNode::row(vec![
            UiNode::styled_text(label, TextStyle::dim()),
            UiNode::text(" "),
            UiNode::styled_text(format!("{}█", self.value), TextStyle::dim()),
        ])
    }
}

/// 历史条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// 条目 ID。
    pub id: String,
    /// 用户消息摘要。
    pub user_message: String,
    /// 助手回复摘要。
    pub assistant_summary: Option<String>,
    /// 时间戳（秒）。
    pub timestamp_secs: u64,
    /// 消息数。
    pub message_count: usize,
    /// 模型。
    pub model: Option<String>,
}

impl HistoryEntry {
    /// 创建历史条目。
    pub fn new(
        id: impl Into<String>,
        user_message: impl Into<String>,
        timestamp_secs: u64,
    ) -> Self {
        Self {
            id: id.into(),
            user_message: user_message.into(),
            assistant_summary: None,
            timestamp_secs,
            message_count: 0,
            model: None,
        }
    }

    /// 设置助手摘要。
    pub fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.assistant_summary = Some(summary.into());
        self
    }

    /// 设置消息数。
    pub fn with_message_count(mut self, count: usize) -> Self {
        self.message_count = count;
        self
    }

    /// 设置模型。
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// 格式化时间戳。
    pub fn format_time(&self, current_secs: u64) -> String {
        self.format_time_for_locale(current_secs, get_language())
    }

    /// 按指定语言格式化时间戳。
    pub fn format_time_for_locale(&self, current_secs: u64, locale: Locale) -> String {
        let catalog = I18nCatalog::builtin();
        let elapsed = current_secs.saturating_sub(self.timestamp_secs);
        if elapsed < 60 {
            catalog.t(locale, "tui.history.time.just_now")
        } else if elapsed < 3600 {
            let count = (elapsed / 60).to_string();
            catalog.t_with_params(
                locale,
                "tui.history.time.minutes_ago",
                &[("count", count.as_str())],
            )
        } else if elapsed < 86400 {
            let count = (elapsed / 3600).to_string();
            catalog.t_with_params(
                locale,
                "tui.history.time.hours_ago",
                &[("count", count.as_str())],
            )
        } else {
            let count = (elapsed / 86400).to_string();
            catalog.t_with_params(
                locale,
                "tui.history.time.days_ago",
                &[("count", count.as_str())],
            )
        }
    }
}

/// 历史搜索状态。
#[derive(Debug, Clone, PartialEq)]
pub struct HistorySearchState {
    /// 查询文本。
    pub query: String,
    /// 光标位置。
    pub cursor: usize,
    /// 所有历史条目。
    pub entries: Vec<HistoryEntry>,
    /// 匹配结果索引。
    filtered_indices: Vec<usize>,
    /// 选中索引。
    pub selected: usize,
    /// 是否打开。
    pub open: bool,
    /// 当前时间（秒）。
    pub current_secs: u64,
    /// 已选择的条目 ID。
    pub selected_id: Option<String>,
}

impl HistorySearchState {
    /// 创建历史搜索。
    pub fn new(entries: Vec<HistoryEntry>) -> Self {
        let indices: Vec<usize> = (0..entries.len()).collect();
        Self {
            query: String::new(),
            cursor: 0,
            entries,
            filtered_indices: indices,
            selected: 0,
            open: false,
            current_secs: 0,
            selected_id: None,
        }
    }

    /// 设置当前时间。
    pub fn with_time(mut self, secs: u64) -> Self {
        self.current_secs = secs;
        self
    }

    /// 打开搜索。
    pub fn open(&mut self) {
        self.open = true;
        self.query.clear();
        self.cursor = 0;
        self.selected = 0;
        self.selected_id = None;
        self.refilter();
    }

    /// 关闭搜索。
    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
    }

    /// 输入字符。
    pub fn input_char(&mut self, ch: char) {
        self.query.insert(self.cursor, ch);
        self.cursor += 1;
        self.refilter();
    }

    /// 退格。
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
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
        if self.query.is_empty() {
            self.filtered_indices = (0..self.entries.len()).collect();
        } else {
            let query_lower = self.query.to_ascii_lowercase();
            self.filtered_indices = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    entry
                        .user_message
                        .to_ascii_lowercase()
                        .contains(&query_lower)
                        || entry
                            .assistant_summary
                            .as_ref()
                            .map(|s| s.to_ascii_lowercase().contains(&query_lower))
                            .unwrap_or(false)
                })
                .map(|(i, _)| i)
                .collect();
        }
        self.selected = self
            .selected
            .min(self.filtered_indices.len().saturating_sub(1));
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.filtered_indices.len() {
            self.selected += 1;
        }
    }

    /// 选择当前条目。
    pub fn select(&mut self) {
        if let Some(&idx) = self.filtered_indices.get(self.selected) {
            self.selected_id = Some(self.entries[idx].id.clone());
            self.open = false;
        }
    }

    /// 获取选中的条目。
    pub fn selected_entry(&self) -> Option<&HistoryEntry> {
        self.filtered_indices
            .get(self.selected)
            .and_then(|&i| self.entries.get(i))
    }

    /// 过滤后的条目数。
    pub fn filtered_count(&self) -> usize {
        self.filtered_indices.len()
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if !self.open {
            return;
        }
        match event.code {
            crate::KeyCode::Escape => self.close(),
            crate::KeyCode::Up => self.move_up(),
            crate::KeyCode::Down => self.move_down(),
            crate::KeyCode::Enter => self.select(),
            crate::KeyCode::Backspace => self.backspace(),
            crate::KeyCode::Char(ch) => self.input_char(ch),
            _ => {}
        }
    }

    /// 渲染历史搜索。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染历史搜索。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let catalog = I18nCatalog::builtin();
        let mut rows = Vec::new();

        // 搜索框
        rows.push(UiNode::row(vec![
            UiNode::styled_text("🔍 ", TextStyle::color(TuiColor::Suggestion)),
            UiNode::text(&self.query),
            UiNode::styled_text("█", TextStyle::dim()),
        ]));
        rows.push(UiNode::EmptyLine);

        // 结果列表
        if self.filtered_indices.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "tui.history.empty"),
                TextStyle::dim(),
            ));
        } else {
            for (display_i, &idx) in self.filtered_indices.iter().enumerate() {
                let entry = &self.entries[idx];
                let selected = display_i == self.selected;
                let prefix = if selected { "> " } else { "  " };
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                let mut parts = vec![
                    UiNode::styled_text(prefix, style.clone()),
                    UiNode::styled_text(&entry.user_message, style),
                ];

                // 时间
                parts.push(UiNode::styled_text(
                    format!(
                        " {}",
                        entry.format_time_for_locale(self.current_secs, locale)
                    ),
                    TextStyle::dim(),
                ));

                // 消息数
                if entry.message_count > 0 {
                    let count = entry.message_count.to_string();
                    parts.push(UiNode::styled_text(
                        format!(
                            " {}",
                            catalog.t_with_params(
                                locale,
                                "tui.history.messages",
                                &[("count", count.as_str())],
                            )
                        ),
                        TextStyle::dim(),
                    ));
                }

                rows.push(UiNode::row(parts));

                // 选中时显示摘要
                if selected {
                    if let Some(summary) = &entry.assistant_summary {
                        rows.push(UiNode::styled_text(
                            format!("    {}", summary),
                            TextStyle::dim(),
                        ));
                    }
                    if let Some(model) = &entry.model {
                        rows.push(UiNode::styled_text(
                            format!(
                                "    {}",
                                catalog.t_with_params(
                                    locale,
                                    "tui.history.model",
                                    &[("model", model.as_str())],
                                )
                            ),
                            TextStyle::dim(),
                        ));
                    }
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "tui.history.navigation"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_entries() -> Vec<HistoryEntry> {
        vec![
            HistoryEntry::new("h1", "How do I read a file in Rust?", 100)
                .with_summary("Use std::fs::read_to_string")
                .with_message_count(4)
                .with_model("claude-sonnet"),
            HistoryEntry::new("h2", "Explain async/await", 200)
                .with_summary("Async/await is for concurrent programming")
                .with_message_count(6),
            HistoryEntry::new("h3", "What is a closure?", 300).with_message_count(2),
        ]
    }

    #[test]
    fn history_entry_builder() {
        let entry = HistoryEntry::new("id1", "test message", 100)
            .with_summary("test summary")
            .with_message_count(4)
            .with_model("gpt-4");
        assert_eq!(entry.id, "id1");
        assert_eq!(entry.user_message, "test message");
        assert!(entry.assistant_summary.is_some());
        assert_eq!(entry.message_count, 4);
    }

    #[test]
    fn history_entry_format_time_localized() {
        let entry = HistoryEntry::new("id1", "test", 100);
        assert_eq!(entry.format_time_for_locale(110, Locale::En), "just now");
        assert_eq!(entry.format_time_for_locale(160, Locale::En), "1m ago");
        assert_eq!(entry.format_time_for_locale(3700, Locale::En), "1h ago");
        assert_eq!(entry.format_time_for_locale(90000, Locale::En), "1d ago");
        assert_eq!(entry.format_time_for_locale(110, Locale::Zh), "刚刚");
        assert_eq!(entry.format_time_for_locale(160, Locale::Zh), "1 分钟前");
        assert_eq!(entry.format_time_for_locale(3700, Locale::Zh), "1 小时前");
        assert_eq!(entry.format_time_for_locale(90000, Locale::Zh), "1 天前");
    }

    #[test]
    fn history_search_new() {
        let state = HistorySearchState::new(sample_entries());
        assert_eq!(state.entries.len(), 3);
        assert!(!state.open);
    }

    #[test]
    fn history_search_open_close() {
        let mut state = HistorySearchState::new(sample_entries());
        state.open();
        assert!(state.open);
        assert!(state.query.is_empty());
        state.close();
        assert!(!state.open);
    }

    #[test]
    fn history_search_filter() {
        let mut state = HistorySearchState::new(sample_entries());
        state.open();
        state.input_char('r');
        state.input_char('u');
        state.input_char('s');
        state.input_char('t');
        assert!(state.filtered_count() >= 1);
        assert_eq!(state.selected_entry().unwrap().id, "h1");
    }

    #[test]
    fn history_search_navigation() {
        let mut state = HistorySearchState::new(sample_entries());
        state.open();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn history_search_select() {
        let mut state = HistorySearchState::new(sample_entries());
        state.open();
        state.selected = 1;
        state.select();
        assert_eq!(state.selected_id.as_deref(), Some("h2"));
        assert!(!state.open);
    }

    #[test]
    fn history_search_backspace() {
        let mut state = HistorySearchState::new(sample_entries());
        state.open();
        state.input_char('a');
        state.input_char('b');
        assert_eq!(state.query, "ab");
        state.backspace();
        assert_eq!(state.query, "a");
    }

    #[test]
    fn history_search_render_localized() {
        let state = HistorySearchState::new(sample_entries()).with_time(400);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.trim().is_empty());

        let mut state = state;
        state.open();
        let english = renderer.render(&state.render_for_locale(Locale::En));
        assert!(english.contains("How do I read a file in Rust?"));
        assert!(english.contains("Use std::fs::read_to_string"));
        assert!(english.contains("model: claude-sonnet"));
        assert!(english.contains("4 msgs"));
        assert!(english.contains("↑↓ Navigate"));

        let chinese = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(chinese.contains("How do I read a file in Rust?"));
        assert!(chinese.contains("Use std::fs::read_to_string"));
        assert!(chinese.contains("模型：claude-sonnet"));
        assert!(chinese.contains("4 条消息"));
        assert!(chinese.contains("↑↓"));
    }

    #[test]
    fn history_search_input_renders_localized_prompt() {
        let state = HistorySearchInputState::new("rust", false);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&state.render_for_locale(Locale::En));
        assert!(english.contains("search prompts: rust█"));

        let chinese = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(chinese.contains("搜索提示： rust█"));
    }

    #[test]
    fn history_search_input_renders_localized_failed_match_prompt() {
        let state = HistorySearchInputState::new("zzz", true);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let english = renderer.render(&state.render_for_locale(Locale::En));
        assert!(english.contains("no matching prompt: zzz█"));

        let chinese = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(chinese.contains("没有匹配的提示： zzz█"));
    }
}
