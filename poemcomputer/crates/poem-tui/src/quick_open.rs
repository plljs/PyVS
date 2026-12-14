//! Quick open 对话框。
//!
//! 提供快速打开文件/命令的模糊搜索对话框。

use crate::{TextStyle, TuiColor, UiNode};

/// Quick open 条目类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickOpenItemType {
    /// 文件。
    File,
    /// 命令。
    Command,
    /// 最近使用。
    Recent,
    /// 符号。
    Symbol,
}

impl QuickOpenItemType {
    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            QuickOpenItemType::File => "📄",
            QuickOpenItemType::Command => "⚡",
            QuickOpenItemType::Recent => "🕐",
            QuickOpenItemType::Symbol => "🔖",
        }
    }
}

/// Quick open 条目。
#[derive(Debug, Clone, PartialEq)]
pub struct QuickOpenItem {
    /// 条目类型。
    pub item_type: QuickOpenItemType,
    /// 显示标签。
    pub label: String,
    /// 描述。
    pub description: Option<String>,
    /// 路径或标识。
    pub path: Option<String>,
    /// 匹配分数（用于排序）。
    pub score: i32,
}

impl QuickOpenItem {
    /// 创建文件条目。
    pub fn file(label: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            item_type: QuickOpenItemType::File,
            label: label.into(),
            description: None,
            path: Some(path.into()),
            score: 0,
        }
    }

    /// 创建命令条目。
    pub fn command(label: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            item_type: QuickOpenItemType::Command,
            label: label.into(),
            description: Some(description.into()),
            path: None,
            score: 0,
        }
    }

    /// 创建最近条目。
    pub fn recent(label: impl Into<String>, path: impl Into<String>) -> Self {
        Self {
            item_type: QuickOpenItemType::Recent,
            label: label.into(),
            description: None,
            path: Some(path.into()),
            score: 0,
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }
}

/// Quick open 状态。
#[derive(Debug, Clone, PartialEq)]
pub struct QuickOpenState {
    /// 搜索查询。
    pub query: String,
    /// 光标位置。
    pub cursor: usize,
    /// 所有条目。
    pub items: Vec<QuickOpenItem>,
    /// 过滤后的条目索引。
    pub filtered: Vec<usize>,
    /// 选中索引（在 filtered 中）。
    pub selected: usize,
    /// 是否打开。
    pub open: bool,
    /// 是否已取消。
    pub cancelled: bool,
    /// 已选择的条目。
    pub chosen: Option<QuickOpenItem>,
    /// 占位文本。
    pub placeholder: String,
    /// 可见行数。
    pub visible_rows: usize,
}

impl QuickOpenState {
    /// 创建 quick open 状态。
    pub fn new(items: Vec<QuickOpenItem>) -> Self {
        let filtered: Vec<usize> = (0..items.len()).collect();
        Self {
            query: String::new(),
            cursor: 0,
            items,
            filtered,
            selected: 0,
            open: false,
            cancelled: false,
            chosen: None,
            placeholder: "Type to search files…".to_string(),
            visible_rows: 8,
        }
    }

    /// 打开对话框。
    pub fn open(&mut self) {
        self.open = true;
        self.cancelled = false;
        self.chosen = None;
        self.query.clear();
        self.cursor = 0;
        self.selected = 0;
        self.update_filter();
    }

    /// 关闭对话框。
    pub fn close(&mut self) {
        self.open = false;
    }

    /// 更新过滤。
    fn update_filter(&mut self) {
        if self.query.is_empty() {
            self.filtered = (0..self.items.len()).collect();
        } else {
            let query_lower = self.query.to_lowercase();
            self.filtered = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, item)| {
                    item.label.to_lowercase().contains(&query_lower)
                        || item
                            .description
                            .as_ref()
                            .map(|d| d.to_lowercase().contains(&query_lower))
                            .unwrap_or(false)
                        || item
                            .path
                            .as_ref()
                            .map(|p| p.to_lowercase().contains(&query_lower))
                            .unwrap_or(false)
                })
                .map(|(i, _)| i)
                .collect();
        }
        if self.selected >= self.filtered.len() {
            self.selected = self.filtered.len().saturating_sub(1);
        }
    }

    /// 输入字符。
    pub fn input_char(&mut self, c: char) {
        self.query.insert(self.cursor, c);
        self.cursor += 1;
        self.selected = 0;
        self.update_filter();
    }

    /// 删除光标前字符。
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.query.remove(self.cursor);
            self.selected = 0;
            self.update_filter();
        }
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.filtered.len() {
            self.selected += 1;
        }
    }

    /// 确认选择。
    pub fn confirm(&mut self) {
        if let Some(&idx) = self.filtered.get(self.selected) {
            self.chosen = Some(self.items[idx].clone());
            self.open = false;
        }
    }

    /// 取消。
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.open = false;
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if !self.open {
            return;
        }
        match event.code {
            crate::KeyCode::Escape => self.cancel(),
            crate::KeyCode::Enter => self.confirm(),
            crate::KeyCode::Up => self.move_up(),
            crate::KeyCode::Down => self.move_down(),
            crate::KeyCode::Backspace => self.backspace(),
            crate::KeyCode::Char(c) => self.input_char(c),
            _ => {}
        }
    }

    /// 渲染对话框。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.57a709c7b167"),
            TextStyle::bold(),
        ));

        // 搜索框
        let query_display = if self.query.is_empty() {
            &self.placeholder
        } else {
            &self.query
        };
        let query_style = if self.query.is_empty() {
            TextStyle::dim()
        } else {
            TextStyle::default()
        };
        rows.push(UiNode::row(vec![
            UiNode::styled_text("⌕ ", TextStyle::default()),
            UiNode::styled_text(query_display, query_style),
        ]));
        rows.push(UiNode::EmptyLine);

        // 结果列表
        let visible = self.filtered.len().min(self.visible_rows);
        for i in 0..visible {
            let idx = self.filtered[i];
            let item = &self.items[idx];
            let selected = i == self.selected;

            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            let mut parts = vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(item.item_type.icon(), TextStyle::default()),
                UiNode::styled_text(" ", TextStyle::default()),
                UiNode::styled_text(&item.label, style),
            ];

            if let Some(ref desc) = item.description {
                parts.push(UiNode::styled_text(format!("  {}", desc), TextStyle::dim()));
            }

            if let Some(ref path) = item.path {
                parts.push(UiNode::styled_text(format!("  {}", path), TextStyle::dim()));
            }

            rows.push(UiNode::row(parts));
        }

        if self.filtered.is_empty() {
            let empty_message = if self.query.trim().is_empty() {
                poem_i18n::t("tui.label.b09b2d53040c")
            } else {
                poem_i18n::t("tui.label.7eaa329a4009")
            };
            rows.push(UiNode::styled_text(empty_message, TextStyle::dim()));
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t_with_params(
                "tui.text.3bfc4cd6119b",
                &[("p0", &format!("{}", self.filtered.len()))],
            ),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_items() -> Vec<QuickOpenItem> {
        vec![
            QuickOpenItem::file("main.rs", "src/main.rs"),
            QuickOpenItem::file("lib.rs", "src/lib.rs"),
            QuickOpenItem::command("help", "Show help"),
            QuickOpenItem::recent("README.md", "README.md"),
        ]
    }

    #[test]
    fn quick_open_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = QuickOpenState::new(sample_items());
        assert_eq!(state.items.len(), 4);
        assert_eq!(state.filtered.len(), 4);
        assert!(!state.open);
        assert_eq!(state.placeholder, "Type to search files…");
        assert_eq!(state.visible_rows, 8);
    }

    #[test]
    fn quick_open_filter() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = QuickOpenState::new(sample_items());
        state.open();
        state.input_char('m');
        state.input_char('a');
        state.input_char('i');
        assert!(state.filtered.len() <= 4);
        // main.rs should match
        assert!(
            state
                .filtered
                .iter()
                .any(|&i| state.items[i].label == "main.rs")
        );
    }

    #[test]
    fn quick_open_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = QuickOpenState::new(sample_items());
        state.open();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn quick_open_confirm() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = QuickOpenState::new(sample_items());
        state.open();
        state.confirm();
        assert!(state.chosen.is_some());
        assert_eq!(state.chosen.as_ref().unwrap().label, "main.rs");
    }

    #[test]
    fn quick_open_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = QuickOpenState::new(sample_items());
        state.open();
        state.cancel();
        assert!(state.cancelled);
        assert!(!state.open);
    }

    #[test]
    fn quick_open_backspace() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = QuickOpenState::new(sample_items());
        state.open();
        state.input_char('x');
        assert!(state.filtered.is_empty());
        state.backspace();
        assert_eq!(state.filtered.len(), 4);
    }

    #[test]
    fn quick_open_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = QuickOpenState::new(sample_items());
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Quick Open"));
        assert!(output.contains("Type to search files…"));
        assert!(output.contains("main.rs"));
        assert!(output.contains("help"));
    }

    #[test]
    fn quick_open_matches_ts_empty_messages() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = QuickOpenState::new(Vec::new());
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Quick Open"));
        assert!(output.contains("⌕ Type to search files…"));
        assert!(output.contains("Start typing to search…"));
        assert!(!output.contains("No results found"));

        let mut state = QuickOpenState::new(sample_items());
        state.open();
        state.input_char('z');
        state.input_char('z');
        state.input_char('z');
        let output = renderer.render(&state.render());
        assert!(output.contains("No matching files"));
        assert!(!output.contains("No results found"));
    }

    #[test]
    fn quick_open_item_types() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(QuickOpenItemType::File.icon(), "📄");
        assert_eq!(QuickOpenItemType::Command.icon(), "⚡");
        assert_eq!(QuickOpenItemType::Recent.icon(), "🕐");
        assert_eq!(QuickOpenItemType::Symbol.icon(), "🔖");
    }
}
