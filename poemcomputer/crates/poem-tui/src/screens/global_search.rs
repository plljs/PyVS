//! 全局搜索屏幕。
//!
//! 本模块对齐 TS 全局搜索对话框，提供跨会话和跨项目搜索。
//! 支持搜索范围过滤、结果高亮、行号显示和模糊匹配。

use crate::{KeyCode, KeyEvent, TextStyle, TuiColor, UiNode, pane};
use poem_i18n::{I18nCatalog, Locale, get_language};

/// 搜索结果类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchResultType {
    /// 消息匹配。
    Message,
    /// 文件匹配。
    File,
    /// 命令匹配。
    Command,
    /// 设置匹配。
    Setting,
}

impl SearchResultType {
    /// 所有搜索类型。
    pub fn all() -> &'static [SearchResultType] {
        &[
            SearchResultType::Message,
            SearchResultType::File,
            SearchResultType::Command,
            SearchResultType::Setting,
        ]
    }

    /// 显示名称。
    pub fn display_name(self) -> String {
        self.display_name_for_locale(Locale::En)
    }

    /// 指定语言的显示名称。
    pub fn display_name_for_locale(self, locale: Locale) -> String {
        let catalog = I18nCatalog::builtin();
        match self {
            SearchResultType::Message => catalog.t(locale, "globalSearch.scope.messages"),
            SearchResultType::File => catalog.t(locale, "globalSearch.scope.files"),
            SearchResultType::Command => catalog.t(locale, "globalSearch.scope.commands"),
            SearchResultType::Setting => catalog.t(locale, "globalSearch.scope.settings"),
        }
    }
}

/// 搜索结果条目。
#[derive(Debug, Clone, PartialEq)]
pub struct SearchResult {
    /// 结果类型。
    pub result_type: SearchResultType,
    /// 标题。
    pub title: String,
    /// 预览文本。
    pub preview: String,
    /// 来源路径。
    pub source: Option<String>,
    /// 相关性分数。
    pub score: f64,
    /// 匹配位置（标题中的字符索引）。
    pub match_positions: Vec<usize>,
    /// 行号（文件结果适用）。
    pub line_number: Option<usize>,
}

impl SearchResult {
    /// 创建搜索结果。
    pub fn new(
        result_type: SearchResultType,
        title: impl Into<String>,
        preview: impl Into<String>,
    ) -> Self {
        Self {
            result_type,
            title: title.into(),
            preview: preview.into(),
            source: None,
            score: 0.0,
            match_positions: Vec::new(),
            line_number: None,
        }
    }

    /// 设置来源。
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// 设置分数。
    pub fn with_score(mut self, score: f64) -> Self {
        self.score = score;
        self
    }

    /// 设置匹配位置。
    pub fn with_match_positions(mut self, positions: Vec<usize>) -> Self {
        self.match_positions = positions;
        self
    }

    /// 设置行号。
    pub fn with_line_number(mut self, line: usize) -> Self {
        self.line_number = Some(line);
        self
    }

    /// 类型图标。
    pub fn type_icon(&self) -> &'static str {
        match self.result_type {
            SearchResultType::Message => "💬",
            SearchResultType::File => "📄",
            SearchResultType::Command => "⌘",
            SearchResultType::Setting => "⚙",
        }
    }

    /// 计算简单匹配分数（0.0-1.0）。
    pub fn compute_score(query: &str, text: &str) -> f64 {
        if query.is_empty() || text.is_empty() {
            return 0.0;
        }
        let query_lower = query.to_ascii_lowercase();
        let text_lower = text.to_ascii_lowercase();

        // 精确匹配
        if text_lower == query_lower {
            return 1.0;
        }
        // 前缀匹配
        if text_lower.starts_with(&query_lower) {
            return 0.9;
        }
        // 包含匹配
        if let Some(pos) = text_lower.find(&query_lower) {
            // 越靠前的匹配分数越高
            return 0.7 - (pos as f64 / text_lower.len() as f64) * 0.3;
        }
        // 子序列匹配
        let mut qi = 0;
        let q_chars: Vec<char> = query_lower.chars().collect();
        for ch in text_lower.chars() {
            if qi < q_chars.len() && ch == q_chars[qi] {
                qi += 1;
            }
        }
        if qi == q_chars.len() {
            return 0.4;
        }
        0.0
    }

    /// 查找匹配位置。
    pub fn find_match_positions(query: &str, text: &str) -> Vec<usize> {
        let query_lower = query.to_ascii_lowercase();
        let text_lower = text.to_ascii_lowercase();
        let mut positions = Vec::new();

        if let Some(start) = text_lower.find(&query_lower) {
            for i in start..start + query.len() {
                positions.push(i);
            }
        }
        positions
    }
}

/// 搜索范围过滤器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchScopeFilter {
    /// 启用的类型。
    pub enabled: Vec<SearchResultType>,
    /// 当前选中的过滤器索引（用于切换）。
    pub selected_index: usize,
}

impl SearchScopeFilter {
    /// 创建全范围过滤器。
    pub fn all() -> Self {
        Self {
            enabled: SearchResultType::all().to_vec(),
            selected_index: 0,
        }
    }

    /// 是否接受该类型。
    pub fn accepts(&self, result_type: SearchResultType) -> bool {
        self.enabled.contains(&result_type)
    }

    /// 切换某类型的启用状态。
    pub fn toggle(&mut self, result_type: SearchResultType) {
        if let Some(pos) = self.enabled.iter().position(|t| *t == result_type) {
            self.enabled.remove(pos);
        } else {
            self.enabled.push(result_type);
        }
    }

    /// 切换到下一个过滤器模式（All → Messages → Files → Commands → Settings → All）。
    pub fn cycle_next(&mut self) {
        self.selected_index = (self.selected_index + 1) % 5;
        self.enabled = match self.selected_index {
            0 => SearchResultType::all().to_vec(),
            1 => vec![SearchResultType::Message],
            2 => vec![SearchResultType::File],
            3 => vec![SearchResultType::Command],
            4 => vec![SearchResultType::Setting],
            _ => SearchResultType::all().to_vec(),
        };
    }

    /// 当前过滤器标签。
    pub fn label(&self) -> String {
        self.label_for_locale(Locale::En)
    }

    /// 指定语言的当前过滤器标签。
    pub fn label_for_locale(&self, locale: Locale) -> String {
        let catalog = I18nCatalog::builtin();
        match self.selected_index {
            0 => catalog.t(locale, "globalSearch.scope.all"),
            1 => SearchResultType::Message.display_name_for_locale(locale),
            2 => SearchResultType::File.display_name_for_locale(locale),
            3 => SearchResultType::Command.display_name_for_locale(locale),
            4 => SearchResultType::Setting.display_name_for_locale(locale),
            _ => catalog.t(locale, "globalSearch.scope.all"),
        }
    }
}

/// 全局搜索状态。
#[derive(Debug, Clone, PartialEq)]
pub struct GlobalSearchState {
    /// 搜索查询。
    pub query: String,
    /// 光标位置。
    pub cursor: usize,
    /// 搜索结果。
    pub results: Vec<SearchResult>,
    /// 过滤后的结果索引。
    pub filtered_indices: Vec<usize>,
    /// 选中索引（在过滤后结果中的位置）。
    pub selected: usize,
    /// 是否已取消。
    pub cancelled: bool,
    /// 是否已选择。
    pub chosen: bool,
    /// 搜索范围标签。
    pub scope_label: String,
    /// 范围过滤器。
    pub scope_filter: SearchScopeFilter,
    /// 是否显示行号。
    pub show_line_numbers: bool,
    /// 最大结果数。
    pub max_results: usize,
}

impl GlobalSearchState {
    /// 创建全局搜索。
    pub fn new(scope_label: impl Into<String>) -> Self {
        Self {
            query: String::new(),
            cursor: 0,
            results: Vec::new(),
            filtered_indices: Vec::new(),
            selected: 0,
            cancelled: false,
            chosen: false,
            scope_label: scope_label.into(),
            scope_filter: SearchScopeFilter::all(),
            show_line_numbers: true,
            max_results: 100,
        }
    }

    /// 默认全局搜索。
    pub fn default_global() -> Self {
        Self::default_global_for_locale(Locale::En)
    }

    /// 指定语言的默认全局搜索。
    pub fn default_global_for_locale(locale: Locale) -> Self {
        Self::new(SearchScopeFilter::all().label_for_locale(locale))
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

    /// 重新过滤结果。
    fn refilter(&mut self) {
        self.filtered_indices = self
            .results
            .iter()
            .enumerate()
            .filter(|(_, r)| self.scope_filter.accepts(r.result_type))
            .map(|(i, _)| i)
            .collect();
        self.selected = self
            .selected
            .min(self.filtered_indices.len().saturating_sub(1));
    }

    /// 更新搜索结果（由外部搜索引擎调用）。
    pub fn set_results(&mut self, results: Vec<SearchResult>) {
        self.results = results;
        self.refilter();
    }

    /// 添加单个结果。
    pub fn add_result(&mut self, result: SearchResult) {
        if self.results.len() < self.max_results {
            let is_filtered = self.scope_filter.accepts(result.result_type);
            self.results.push(result);
            if is_filtered {
                self.filtered_indices.push(self.results.len() - 1);
            }
        }
    }

    /// 切换范围过滤器。
    pub fn cycle_scope(&mut self) {
        self.scope_filter.cycle_next();
        self.refilter();
    }

    /// 获取过滤后的结果数量。
    pub fn filtered_count(&self) -> usize {
        self.filtered_indices.len()
    }

    /// 获取当前选中的结果。
    pub fn selected_result(&self) -> Option<&SearchResult> {
        self.filtered_indices
            .get(self.selected)
            .and_then(|&i| self.results.get(i))
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.filtered_indices.len() {
            self.selected += 1;
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        if self.selected > 0 {
            self.selected -= 1;
        }
    }

    /// 选择当前结果。
    pub fn choose(&mut self) {
        if !self.filtered_indices.is_empty() {
            self.chosen = true;
        }
    }

    /// 移动光标到行首。
    pub fn cursor_home(&mut self) {
        self.cursor = 0;
    }

    /// 移动光标到行尾。
    pub fn cursor_end(&mut self) {
        self.cursor = self.query.len();
    }

    /// 光标左移。
    pub fn cursor_left(&mut self) {
        if self.cursor > 0 {
            let prev = self.query[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.cursor = prev;
        }
    }

    /// 光标右移。
    pub fn cursor_right(&mut self) {
        if self.cursor < self.query.len() {
            let next = self.query[self.cursor..]
                .char_indices()
                .nth(1)
                .map(|(i, _)| self.cursor + i)
                .unwrap_or(self.query.len());
            self.cursor = next;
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
            KeyCode::Tab => self.cycle_scope(),
            KeyCode::Home => self.cursor_home(),
            KeyCode::End => self.cursor_end(),
            KeyCode::Left => self.cursor_left(),
            KeyCode::Right => self.cursor_right(),
            KeyCode::Char(ch) => self.input_char(ch),
            _ => {}
        }
    }

    /// 渲染高亮标题。
    fn render_highlighted_title(&self, result: &SearchResult, selected: bool) -> String {
        let base_style = if selected { "▸ " } else { "  " };
        let icon = result.type_icon();

        let line_num = result
            .line_number
            .map(|n| format!(":{} ", n))
            .unwrap_or_default();

        let source = result
            .source
            .as_deref()
            .map(|s| format!(" [{s}]"))
            .unwrap_or_default();

        format!(
            "{}{} {}{}{}{}",
            base_style,
            icon,
            line_num,
            result.title,
            if result.match_positions.is_empty() {
                String::new()
            } else {
                format!(" ({})", result.match_positions.len())
            },
            source,
        )
    }

    /// 渲染全局搜索。
    pub fn render(&self) -> UiNode {
        self.render_for_locale(get_language())
    }

    /// 按指定语言渲染全局搜索。
    pub fn render_for_locale(&self, locale: Locale) -> UiNode {
        let catalog = I18nCatalog::builtin();
        let mut rows = vec![UiNode::row(vec![
            UiNode::styled_text(catalog.t(locale, "globalSearch.title"), TextStyle::bold()),
            UiNode::text("  "),
            UiNode::styled_text(
                format!("[{}]", self.scope_filter.label_for_locale(locale)),
                TextStyle::dim(),
            ),
        ])];
        rows.push(UiNode::EmptyLine);

        // 搜索框
        let cursor_display = if self.cursor >= self.query.len() {
            "█".to_string()
        } else {
            "▌".to_string()
        };
        rows.push(UiNode::row(vec![
            UiNode::styled_text("🔍 ", TextStyle::default()),
            UiNode::text(&self.query),
            UiNode::styled_text(cursor_display, TextStyle::dim()),
        ]));

        // 结果计数
        if !self.query.is_empty() {
            let count = self.filtered_count();
            let total = self.results.len();
            let count_text = if count == total {
                catalog.t_with_params(
                    locale,
                    "globalSearch.results",
                    &[("count", &count.to_string())],
                )
            } else {
                catalog.t_with_params(
                    locale,
                    "globalSearch.resultsFiltered",
                    &[("count", &count.to_string()), ("total", &total.to_string())],
                )
            };
            rows.push(UiNode::styled_text(count_text, TextStyle::dim()));
        }

        rows.push(UiNode::EmptyLine);

        // 结果
        if self.query.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "globalSearch.emptyPrompt"),
                TextStyle::dim(),
            ));
        } else if self.filtered_indices.is_empty() {
            rows.push(UiNode::styled_text(
                catalog.t(locale, "globalSearch.noResults"),
                TextStyle::dim(),
            ));
        } else {
            for (display_i, &result_i) in self.filtered_indices.iter().enumerate() {
                let result = &self.results[result_i];
                let selected = display_i == self.selected;
                let style = if selected {
                    TextStyle::color(TuiColor::Suggestion)
                } else {
                    TextStyle::default()
                };

                rows.push(UiNode::styled_text(
                    self.render_highlighted_title(result, selected),
                    style,
                ));

                if selected {
                    rows.push(UiNode::styled_text(
                        format!("    {}", result.preview),
                        TextStyle::dim(),
                    ));
                }
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            catalog.t(locale, "globalSearch.footer"),
            TextStyle::dim(),
        ));

        pane(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_search_render() {
        let mut state = GlobalSearchState::default_global();
        state.query = "test".to_string();
        state.cursor = 4;
        state.set_results(vec![
            SearchResult::new(
                SearchResultType::Message,
                "Test message",
                "Hello test world",
            )
            .with_source("session-1"),
            SearchResult::new(SearchResultType::File, "test.rs", "fn test() {}"),
        ]);

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::En));
        assert!(output.contains("Global Search"));
        assert!(output.contains("test"));
        assert!(output.contains("Test message"));
    }

    #[test]
    fn global_search_render_uses_chinese_locale() {
        let mut state = GlobalSearchState::default_global_for_locale(Locale::Zh);
        state.query = "missing".to_string();
        state.cursor = state.query.len();
        state.set_results(Vec::new());

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render_for_locale(Locale::Zh));
        assert!(output.contains("全局搜索"));
        assert!(output.contains("[全部]"));
        assert!(output.contains("未找到结果"));
        assert!(output.contains("↑↓ 导航  Tab 过滤  Enter 选择  Esc 取消"));
    }

    #[test]
    fn global_search_navigation() {
        let mut state = GlobalSearchState::default_global();
        state.query = "q".to_string();
        state.set_results(vec![
            SearchResult::new(SearchResultType::Message, "A", "preview a"),
            SearchResult::new(SearchResultType::Message, "B", "preview b"),
        ]);

        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn global_search_choose() {
        let mut state = GlobalSearchState::default_global();
        state.query = "q".to_string();
        state.set_results(vec![SearchResult::new(
            SearchResultType::Message,
            "A",
            "preview",
        )]);
        state.choose();
        assert!(state.chosen);
    }

    #[test]
    fn global_search_cancel() {
        let mut state = GlobalSearchState::default_global();
        state.apply_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(state.cancelled);
    }

    #[test]
    fn global_search_input() {
        let mut state = GlobalSearchState::default_global();
        state.input_char('h');
        state.input_char('i');
        assert_eq!(state.query, "hi");
        state.backspace();
        assert_eq!(state.query, "h");
    }

    #[test]
    fn search_result_type_icon() {
        assert_eq!(
            SearchResult::new(SearchResultType::Message, "a", "b").type_icon(),
            "💬"
        );
        assert_eq!(
            SearchResult::new(SearchResultType::File, "a", "b").type_icon(),
            "📄"
        );
    }

    // ── Scope Filter Tests ──

    #[test]
    fn scope_filter_all_accepts_everything() {
        let filter = SearchScopeFilter::all();
        assert!(filter.accepts(SearchResultType::Message));
        assert!(filter.accepts(SearchResultType::File));
        assert!(filter.accepts(SearchResultType::Command));
        assert!(filter.accepts(SearchResultType::Setting));
    }

    #[test]
    fn scope_filter_toggle() {
        let mut filter = SearchScopeFilter::all();
        filter.toggle(SearchResultType::File);
        assert!(!filter.accepts(SearchResultType::File));
        assert!(filter.accepts(SearchResultType::Message));
        filter.toggle(SearchResultType::File);
        assert!(filter.accepts(SearchResultType::File));
    }

    #[test]
    fn scope_filter_cycle() {
        let mut filter = SearchScopeFilter::all();
        assert_eq!(filter.label(), "All");
        filter.cycle_next();
        assert_eq!(filter.label(), "Messages");
        assert!(filter.accepts(SearchResultType::Message));
        assert!(!filter.accepts(SearchResultType::File));
        filter.cycle_next();
        assert_eq!(filter.label(), "Files");
        filter.cycle_next();
        assert_eq!(filter.label(), "Commands");
        filter.cycle_next();
        assert_eq!(filter.label(), "Settings");
        filter.cycle_next();
        assert_eq!(filter.label(), "All");
    }

    // ── Scoring Tests ──

    #[test]
    fn compute_score_exact_match() {
        let score = SearchResult::compute_score("test", "test");
        assert_eq!(score, 1.0);
    }

    #[test]
    fn compute_score_prefix_match() {
        let score = SearchResult::compute_score("test", "testing");
        assert!(score > 0.8);
    }

    #[test]
    fn compute_score_contains_match() {
        let score = SearchResult::compute_score("test", "this is a test");
        assert!(score > 0.3);
        assert!(score < 0.8);
    }

    #[test]
    fn compute_score_no_match() {
        let score = SearchResult::compute_score("xyz", "hello world");
        assert_eq!(score, 0.0);
    }

    #[test]
    fn compute_score_case_insensitive() {
        let score = SearchResult::compute_score("TEST", "test");
        assert_eq!(score, 1.0);
    }

    // ── Match Position Tests ──

    #[test]
    fn find_match_positions_basic() {
        let positions = SearchResult::find_match_positions("test", "this is a test");
        assert_eq!(positions, vec![10, 11, 12, 13]);
    }

    #[test]
    fn find_match_positions_no_match() {
        let positions = SearchResult::find_match_positions("xyz", "hello");
        assert!(positions.is_empty());
    }

    #[test]
    fn find_match_positions_case_insensitive() {
        let positions = SearchResult::find_match_positions("Test", "test");
        assert_eq!(positions, vec![0, 1, 2, 3]);
    }

    // ── Enhanced Result Tests ──

    #[test]
    fn search_result_with_line_number() {
        let result = SearchResult::new(SearchResultType::File, "main.rs", "fn main() {}")
            .with_line_number(42);
        assert_eq!(result.line_number, Some(42));
    }

    #[test]
    fn search_result_with_score() {
        let result = SearchResult::new(SearchResultType::Message, "a", "b").with_score(0.85);
        assert_eq!(result.score, 0.85);
    }

    #[test]
    fn search_result_with_match_positions() {
        let result = SearchResult::new(SearchResultType::File, "test.rs", "fn test() {}")
            .with_match_positions(vec![0, 1, 2, 3]);
        assert_eq!(result.match_positions.len(), 4);
    }

    // ── Filtered Search Tests ──

    #[test]
    fn filtered_results_respect_scope() {
        let mut state = GlobalSearchState::default_global();
        state.query = "test".to_string();
        state.set_results(vec![
            SearchResult::new(SearchResultType::Message, "msg", "preview"),
            SearchResult::new(SearchResultType::File, "file.rs", "preview"),
            SearchResult::new(SearchResultType::Command, "cmd", "preview"),
        ]);
        assert_eq!(state.filtered_count(), 3);

        state.scope_filter.cycle_next(); // Messages only
        state.refilter();
        assert_eq!(state.filtered_count(), 1);
    }

    #[test]
    fn add_result_respects_max() {
        let mut state = GlobalSearchState::default_global();
        state.max_results = 2;
        state.add_result(SearchResult::new(SearchResultType::Message, "A", "a"));
        state.add_result(SearchResult::new(SearchResultType::Message, "B", "b"));
        state.add_result(SearchResult::new(SearchResultType::Message, "C", "c"));
        assert_eq!(state.results.len(), 2);
    }

    #[test]
    fn selected_result_returns_correct_item() {
        let mut state = GlobalSearchState::default_global();
        state.query = "q".to_string();
        state.set_results(vec![
            SearchResult::new(SearchResultType::Message, "First", "a"),
            SearchResult::new(SearchResultType::Message, "Second", "b"),
        ]);
        assert_eq!(state.selected_result().unwrap().title, "First");
        state.move_down();
        assert_eq!(state.selected_result().unwrap().title, "Second");
    }

    #[test]
    fn global_search_cursor_movement() {
        let mut state = GlobalSearchState::default_global();
        state.input_char('h');
        state.input_char('e');
        state.input_char('l');
        state.input_char('l');
        state.input_char('o');
        assert_eq!(state.cursor, 5);

        state.cursor_left();
        state.cursor_left();
        assert_eq!(state.cursor, 3);

        state.cursor_right();
        assert_eq!(state.cursor, 4);

        state.cursor_home();
        assert_eq!(state.cursor, 0);

        state.cursor_end();
        assert_eq!(state.cursor, 5);
    }

    #[test]
    fn global_search_tab_cycles_scope() {
        let mut state = GlobalSearchState::default_global();
        state.apply_key(&KeyEvent::plain(KeyCode::Tab));
        assert_eq!(state.scope_filter.label(), "Messages");
    }

    #[test]
    fn search_result_type_display_names() {
        assert_eq!(SearchResultType::Message.display_name(), "Messages");
        assert_eq!(SearchResultType::File.display_name(), "Files");
        assert_eq!(SearchResultType::Command.display_name(), "Commands");
        assert_eq!(SearchResultType::Setting.display_name(), "Settings");
        assert_eq!(
            SearchResultType::Message.display_name_for_locale(Locale::Zh),
            "消息"
        );
    }
}
