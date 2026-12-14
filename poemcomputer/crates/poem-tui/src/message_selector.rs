//! 消息选择器。
//!
//! 提供 j/k 导航的消息选择模式，支持多选和批量操作。

use crate::{TextStyle, TuiColor, UiNode};

const REWIND_VISIBLE_MESSAGES: usize = 7;
const CURRENT_PROMPT_INDEX: usize = usize::MAX;

/// 消息选择模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectorMode {
    /// 单选。
    Single,
    /// 多选。
    Multi,
}

/// 选择的消息条目。
#[derive(Debug, Clone, PartialEq)]
pub struct SelectableMessage {
    /// 消息索引。
    pub index: usize,
    /// 角色标签。
    pub role: String,
    /// 内容摘要（前 80 字符）。
    pub summary: String,
    /// 是否被选中。
    pub selected: bool,
    /// Token 数。
    pub tokens: Option<u64>,
    /// 是否为旧版 MessageSelector 追加的当前输入虚拟项。
    pub is_current: bool,
}

impl SelectableMessage {
    /// 创建可选消息。
    pub fn new(index: usize, role: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            index,
            role: role.into(),
            summary: summary.into(),
            selected: false,
            tokens: None,
            is_current: false,
        }
    }

    /// 创建旧版 rewind 选择器中的当前输入虚拟项。
    pub fn current_prompt() -> Self {
        Self {
            index: CURRENT_PROMPT_INDEX,
            role: "user".to_string(),
            summary: "(current)".to_string(),
            selected: false,
            tokens: None,
            is_current: true,
        }
    }

    /// 设置 token 数。
    pub fn with_tokens(mut self, tokens: u64) -> Self {
        self.tokens = Some(tokens);
        self
    }
}

/// 消息选择器状态。
#[derive(Debug, Clone, PartialEq)]
pub struct MessageSelectorState {
    /// 可选消息列表。
    pub messages: Vec<SelectableMessage>,
    /// 当前光标位置。
    pub cursor: usize,
    /// 选择模式。
    pub mode: SelectorMode,
    /// 是否激活。
    pub active: bool,
    /// 是否已取消。
    pub cancelled: bool,
    /// 是否已完成选择。
    pub done: bool,
    /// 可见行数。
    pub visible_rows: usize,
    /// 滚动偏移。
    pub scroll_offset: usize,
    /// 是否按 TS MessageSelector 的可见窗口居中策略定位。
    pub center_visible_window: bool,
}

impl MessageSelectorState {
    /// 创建消息选择器。
    pub fn new(messages: Vec<SelectableMessage>, mode: SelectorMode) -> Self {
        Self {
            messages,
            cursor: 0,
            mode,
            active: false,
            cancelled: false,
            done: false,
            visible_rows: 15,
            scroll_offset: 0,
            center_visible_window: false,
        }
    }

    /// 创建 TS rewind MessageSelector 兼容状态。
    ///
    /// 旧版 MessageSelector 会在可选用户消息之后追加一个 "(current)" 虚拟项，
    /// 默认聚焦到最后一项，并以 7 行窗口让当前项尽量位于可见区域中间。
    pub fn new_rewind(mut messages: Vec<SelectableMessage>) -> Self {
        messages.push(SelectableMessage::current_prompt());
        let cursor = messages.len().saturating_sub(1);
        let scroll_offset = centered_scroll_offset(cursor, messages.len(), REWIND_VISIBLE_MESSAGES);
        Self {
            messages,
            cursor,
            mode: SelectorMode::Single,
            active: false,
            cancelled: false,
            done: false,
            visible_rows: REWIND_VISIBLE_MESSAGES,
            scroll_offset,
            center_visible_window: true,
        }
    }

    /// 激活选择器。
    pub fn activate(&mut self) {
        self.active = true;
        self.cancelled = false;
        self.done = false;
    }

    /// 向上移动 (k)。
    pub fn move_up(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.adjust_scroll();
        }
    }

    /// 向下移动 (j)。
    pub fn move_down(&mut self) {
        if self.cursor + 1 < self.messages.len() {
            self.cursor += 1;
            self.adjust_scroll();
        }
    }

    /// 跳到第一行 (g)。
    pub fn go_top(&mut self) {
        self.cursor = 0;
        self.scroll_offset = 0;
    }

    /// 跳到最后一行 (G)。
    pub fn go_bottom(&mut self) {
        self.cursor = self.messages.len().saturating_sub(1);
        self.adjust_scroll();
    }

    /// 切换选中 (Space)。
    pub fn toggle(&mut self) {
        if let Some(msg) = self.messages.get_mut(self.cursor) {
            msg.selected = !msg.selected;
        }
    }

    /// 确认选择 (Enter)。
    pub fn confirm(&mut self) {
        self.done = true;
        self.active = false;
    }

    /// 取消 (Escape)。
    pub fn cancel(&mut self) {
        self.cancelled = true;
        self.active = false;
    }

    /// 全选 (a)。
    pub fn select_all(&mut self) {
        for msg in &mut self.messages {
            msg.selected = true;
        }
    }

    /// 反选。
    pub fn invert_selection(&mut self) {
        for msg in &mut self.messages {
            msg.selected = !msg.selected;
        }
    }

    /// 调整滚动偏移。
    fn adjust_scroll(&mut self) {
        if self.center_visible_window {
            self.scroll_offset =
                centered_scroll_offset(self.cursor, self.messages.len(), self.visible_rows);
            return;
        }
        if self.cursor < self.scroll_offset {
            self.scroll_offset = self.cursor;
        } else if self.cursor >= self.scroll_offset + self.visible_rows {
            self.scroll_offset = self.cursor - self.visible_rows + 1;
        }
    }

    /// 获取选中的消息索引。
    pub fn selected_indices(&self) -> Vec<usize> {
        self.messages
            .iter()
            .filter(|m| m.selected)
            .map(|m| m.index)
            .collect()
    }

    /// 获取选中数量。
    pub fn selected_count(&self) -> usize {
        self.messages.iter().filter(|m| m.selected).count()
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) {
        if !self.active {
            return;
        }
        match event.code {
            crate::KeyCode::Char('j') | crate::KeyCode::Down => self.move_down(),
            crate::KeyCode::Char('k') | crate::KeyCode::Up => self.move_up(),
            crate::KeyCode::Char('g') => self.go_top(),
            crate::KeyCode::Char('G') => self.go_bottom(),
            crate::KeyCode::Char(' ') => self.toggle(),
            crate::KeyCode::Char('a') => self.select_all(),
            crate::KeyCode::Char('v') => self.invert_selection(),
            crate::KeyCode::Enter => self.confirm(),
            crate::KeyCode::Escape => self.cancel(),
            _ => {}
        }
    }

    /// 渲染选择器。
    pub fn render(&self) -> UiNode {
        if !self.active {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 标题
        let title = match self.mode {
            SelectorMode::Single => poem_i18n::t("tui.label.900d1fbc2835"),
            SelectorMode::Multi => poem_i18n::t("tui.label.43f8a40d0f41"),
        };
        rows.push(UiNode::styled_text(title, TextStyle::bold()));
        rows.push(UiNode::EmptyLine);

        // 消息列表
        let end = (self.scroll_offset + self.visible_rows).min(self.messages.len());
        for i in self.scroll_offset..end {
            let msg = &self.messages[i];
            let is_cursor = i == self.cursor;

            let prefix = if is_cursor { "> " } else { "  " };
            let check = if msg.selected { "✓ " } else { "  " };

            let role_style = match msg.role.as_str() {
                "user" => TextStyle::color(TuiColor::AnsiCyan),
                "assistant" => TextStyle::color(TuiColor::AnsiBlue),
                "system" => TextStyle::color(TuiColor::AnsiMagenta),
                _ => TextStyle::dim(),
            };

            let summary = if msg.is_current {
                "(current)"
            } else {
                &msg.summary
            };
            let token_suffix = msg
                .tokens
                .map(|tokens| format!(" ({tokens} tokens)"))
                .unwrap_or_default();

            if is_cursor {
                // 全行橙色背景使目标在仅靠彩色前缀容易被忽略的终端中变得明确。
                rows.push(UiNode::styled_text(
                    format!("{prefix}{check}[{}] {summary}{token_suffix}", msg.role),
                    TextStyle::color_with_background(
                        TuiColor::AnsiBlack,
                        TuiColor::Rgb(255, 165, 0),
                    ),
                ));
            } else {
                rows.push(UiNode::row(vec![
                    UiNode::styled_text(prefix, TextStyle::default()),
                    UiNode::styled_text(check, TextStyle::color(TuiColor::Success)),
                    UiNode::styled_text(format!("[{}] ", msg.role), role_style),
                    UiNode::styled_text(summary, TextStyle::default()),
                    UiNode::styled_text(token_suffix, TextStyle::dim()),
                ]));
            }
        }

        // 滚动指示
        if self.messages.len() > self.visible_rows {
            rows.push(UiNode::EmptyLine);
            rows.push(UiNode::styled_text(
                format!(
                    "Showing {}-{}/{}",
                    self.scroll_offset + 1,
                    end,
                    self.messages.len()
                ),
                TextStyle::dim(),
            ));
        }

        rows.push(UiNode::EmptyLine);

        // 状态行
        if self.mode == SelectorMode::Multi {
            rows.push(UiNode::styled_text(
                format!("{} selected", self.selected_count()),
                TextStyle::color(TuiColor::Suggestion),
            ));
        }

        // 帮助
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.1fbb351513c9"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

fn centered_scroll_offset(cursor: usize, total: usize, visible_rows: usize) -> usize {
    if total == 0 || visible_rows == 0 || total <= visible_rows {
        return 0;
    }
    let half = visible_rows / 2;
    cursor
        .saturating_sub(half)
        .min(total.saturating_sub(visible_rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_messages() -> Vec<SelectableMessage> {
        vec![
            SelectableMessage::new(0, "user", "Hello, how are you?"),
            SelectableMessage::new(1, "assistant", "I'm doing well, thanks!"),
            SelectableMessage::new(2, "user", "Tell me about Rust"),
            SelectableMessage::new(3, "assistant", "Rust is a systems language..."),
            SelectableMessage::new(4, "user", "What about error handling?"),
        ]
    }

    #[test]
    fn message_selector_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = MessageSelectorState::new(sample_messages(), SelectorMode::Single);
        assert_eq!(state.messages.len(), 5);
        assert_eq!(state.cursor, 0);
        assert!(!state.active);
    }

    #[test]
    fn message_selector_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Single);
        state.activate();
        state.move_down();
        assert_eq!(state.cursor, 1);
        state.move_down();
        assert_eq!(state.cursor, 2);
        state.move_up();
        assert_eq!(state.cursor, 1);
    }

    #[test]
    fn message_selector_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Multi);
        state.activate();
        state.toggle();
        assert!(state.messages[0].selected);
        state.toggle();
        assert!(!state.messages[0].selected);
    }

    #[test]
    fn message_selector_select_all() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Multi);
        state.activate();
        state.select_all();
        assert_eq!(state.selected_count(), 5);
    }

    #[test]
    fn message_selector_invert() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Multi);
        state.activate();
        state.toggle(); // select first
        state.invert_selection();
        assert!(!state.messages[0].selected);
        assert!(state.messages[1].selected);
    }

    #[test]
    fn message_selector_go_top_bottom() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Single);
        state.activate();
        state.go_bottom();
        assert_eq!(state.cursor, 4);
        state.go_top();
        assert_eq!(state.cursor, 0);
    }

    #[test]
    fn message_selector_confirm() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Multi);
        state.activate();
        state.toggle(); // select index 0
        state.move_down();
        state.move_down();
        state.toggle(); // select index 2
        state.confirm();
        assert!(state.done);
        assert_eq!(state.selected_indices(), vec![0, 2]);
    }

    #[test]
    fn message_selector_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Single);
        state.activate();
        state.cancel();
        assert!(state.cancelled);
        assert!(!state.active);
    }

    #[test]
    fn message_selector_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages: Vec<SelectableMessage> = (0..50)
            .map(|i| SelectableMessage::new(i, "user", format!("Message {}", i)))
            .collect();
        let mut state = MessageSelectorState::new(messages, SelectorMode::Single);
        state.visible_rows = 10;
        state.activate();
        for _ in 0..20 {
            state.move_down();
        }
        assert!(state.scroll_offset > 0);
        assert!(state.cursor >= state.scroll_offset);
    }

    #[test]
    fn message_selector_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Multi);
        state.activate();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 25).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Select Messages"));
        assert!(output.contains("Hello"));
        assert!(output.contains("j/k"));
    }

    #[test]
    fn message_selector_highlights_cursor_with_orange_background() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageSelectorState::new(sample_messages(), SelectorMode::Single);
        state.activate();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 25).unwrap(),
            crate::RenderOptions::terminal(),
        );

        let output = renderer.render(&state.render());
        assert!(
            output.contains("48;2;255;165;0"),
            "selected message did not use the orange row background: {output:?}"
        );
        assert!(output.contains("Hello, how are you?"));
    }

    #[test]
    fn selectable_message_tokens() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = SelectableMessage::new(0, "user", "test").with_tokens(100);
        assert_eq!(msg.tokens, Some(100));
    }

    #[test]
    fn rewind_selector_appends_current_prompt_and_focuses_it_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = MessageSelectorState::new_rewind(sample_messages());

        assert_eq!(state.visible_rows, 7);
        assert!(state.center_visible_window);
        assert_eq!(state.messages.len(), 6);
        assert_eq!(state.cursor, 5);
        assert!(state.messages[5].is_current);
        assert_eq!(state.messages[5].summary, "(current)");
    }

    #[test]
    fn rewind_selector_centers_visible_window_like_ts_message_selector() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages: Vec<SelectableMessage> = (0..20)
            .map(|i| SelectableMessage::new(i, "user", format!("Message {i}")))
            .collect();
        let mut state = MessageSelectorState::new_rewind(messages);

        // TS: max(0, min(selectedIndex - floor(7 / 2), optionCount - 7)).
        assert_eq!(state.messages.len(), 21);
        assert_eq!(state.cursor, 20);
        assert_eq!(state.scroll_offset, 14);

        state.cursor = 10;
        state.adjust_scroll();
        assert_eq!(state.scroll_offset, 7);

        state.cursor = 2;
        state.adjust_scroll();
        assert_eq!(state.scroll_offset, 0);
    }

    #[test]
    fn rewind_selector_navigation_recenters_window() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages: Vec<SelectableMessage> = (0..12)
            .map(|i| SelectableMessage::new(i, "user", format!("Message {i}")))
            .collect();
        let mut state = MessageSelectorState::new_rewind(messages);
        state.activate();

        assert_eq!(state.cursor, 12);
        assert_eq!(state.scroll_offset, 6);

        state.move_up();
        assert_eq!(state.cursor, 11);
        assert_eq!(state.scroll_offset, 6);

        for _ in 0..5 {
            state.move_up();
        }
        assert_eq!(state.cursor, 6);
        assert_eq!(state.scroll_offset, 3);
    }
}
