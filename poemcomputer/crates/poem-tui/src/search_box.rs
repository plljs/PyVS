//! 搜索框组件。
//!
//! 提供通用的搜索输入框 UI。

use crate::{TextStyle, UiNode};

/// 搜索框状态。
#[derive(Debug, Clone, PartialEq)]
pub struct SearchBoxState {
    /// 搜索查询。
    pub query: String,
    /// 光标位置。
    pub cursor: usize,
    /// 是否激活。
    pub active: bool,
    /// 匹配数。
    pub match_count: usize,
    /// 当前匹配索引。
    pub current_match: usize,
    /// 占位文本。
    pub placeholder: String,
    /// 是否显示匹配计数。
    pub show_count: bool,
    /// 终端是否聚焦；聚焦时用反显字符表示光标。
    pub terminal_focused: bool,
}

impl SearchBoxState {
    /// 创建搜索框。
    pub fn new() -> Self {
        Self {
            query: String::new(),
            cursor: 0,
            active: false,
            match_count: 0,
            current_match: 0,
            placeholder: "Search…".to_string(),
            show_count: true,
            terminal_focused: true,
        }
    }

    /// 激活搜索框。
    pub fn activate(&mut self) {
        self.active = true;
    }

    /// 停用搜索框。
    pub fn deactivate(&mut self) {
        self.active = false;
    }

    /// 输入字符。
    pub fn input_char(&mut self, c: char) {
        self.query.insert(self.cursor, c);
        self.cursor += 1;
    }

    /// 删除光标前字符。
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            self.cursor -= 1;
            self.query.remove(self.cursor);
        }
    }

    /// 清空查询。
    pub fn clear(&mut self) {
        self.query.clear();
        self.cursor = 0;
        self.match_count = 0;
        self.current_match = 0;
    }

    /// 下一个匹配。
    pub fn next_match(&mut self) {
        if self.match_count > 0 {
            self.current_match = (self.current_match + 1) % self.match_count;
        }
    }

    /// 上一个匹配。
    pub fn prev_match(&mut self) {
        if self.match_count > 0 {
            self.current_match = if self.current_match == 0 {
                self.match_count - 1
            } else {
                self.current_match - 1
            };
        }
    }

    /// 渲染搜索框。
    pub fn render(&self) -> UiNode {
        let mut parts = vec![UiNode::styled_text(
            "⌕ ",
            if self.active {
                TextStyle::default()
            } else {
                TextStyle::dim()
            },
        )];

        if self.active && self.terminal_focused {
            let cursor_parts = cursor_parts(&self.query, &self.placeholder, self.cursor);
            parts.extend(cursor_parts);
        } else {
            let query_display = if self.query.is_empty() {
                &self.placeholder
            } else {
                &self.query
            };
            let query_style = if self.query.is_empty() || !self.active {
                TextStyle::dim()
            } else {
                TextStyle::default()
            };
            parts.push(UiNode::styled_text(query_display, query_style));
        }

        if self.show_count && !self.query.is_empty() {
            parts.push(UiNode::styled_text(
                format!(" {}/{}", self.current_match + 1, self.match_count),
                TextStyle::dim(),
            ));
        }

        UiNode::row(parts)
    }
}

fn cursor_parts(query: &str, placeholder: &str, cursor: usize) -> Vec<UiNode> {
    if query.is_empty() {
        let mut chars = placeholder.chars();
        let first = chars.next().unwrap_or(' ');
        let rest: String = chars.collect();
        let mut nodes = vec![UiNode::styled_text(
            first.to_string(),
            TextStyle {
                inverse: true,
                ..TextStyle::default()
            },
        )];
        if !rest.is_empty() {
            nodes.push(UiNode::styled_text(rest, TextStyle::dim()));
        }
        return nodes;
    }

    let chars: Vec<char> = query.chars().collect();
    let cursor = cursor.min(chars.len());
    let before: String = chars[..cursor].iter().collect();
    let cursor_char = chars.get(cursor).copied().unwrap_or(' ');
    let after: String = if cursor < chars.len() {
        chars[cursor + 1..].iter().collect()
    } else {
        String::new()
    };

    let mut nodes = Vec::new();
    if !before.is_empty() {
        nodes.push(UiNode::styled_text(before, TextStyle::default()));
    }
    nodes.push(UiNode::styled_text(
        cursor_char.to_string(),
        TextStyle {
            inverse: true,
            ..TextStyle::default()
        },
    ));
    if !after.is_empty() {
        nodes.push(UiNode::styled_text(after, TextStyle::default()));
    }
    nodes
}

impl Default for SearchBoxState {
    fn default() -> Self {
        Self::new()
    }
}

/// 处理搜索框按键。
pub fn handle_search_key(state: &mut SearchBoxState, event: &crate::KeyEvent) -> bool {
    match event.code {
        crate::KeyCode::Char(c) => {
            state.input_char(c);
            true
        }
        crate::KeyCode::Backspace => {
            state.backspace();
            true
        }
        crate::KeyCode::Enter => {
            state.next_match();
            true
        }
        crate::KeyCode::Escape => {
            state.deactivate();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_box_new() {
        let state = SearchBoxState::new();
        assert!(state.query.is_empty());
        assert!(!state.active);
        assert_eq!(state.placeholder, "Search…");
    }

    #[test]
    fn search_box_input() {
        let mut state = SearchBoxState::new();
        state.activate();
        state.input_char('h');
        state.input_char('i');
        assert_eq!(state.query, "hi");
        assert_eq!(state.cursor, 2);
    }

    #[test]
    fn search_box_backspace() {
        let mut state = SearchBoxState::new();
        state.input_char('a');
        state.input_char('b');
        state.backspace();
        assert_eq!(state.query, "a");
    }

    #[test]
    fn search_box_clear() {
        let mut state = SearchBoxState::new();
        state.input_char('t');
        state.match_count = 5;
        state.clear();
        assert!(state.query.is_empty());
        assert_eq!(state.match_count, 0);
    }

    #[test]
    fn search_box_navigation() {
        let mut state = SearchBoxState::new();
        state.match_count = 3;
        state.next_match();
        assert_eq!(state.current_match, 1);
        state.next_match();
        assert_eq!(state.current_match, 2);
        state.next_match();
        assert_eq!(state.current_match, 0);
        state.prev_match();
        assert_eq!(state.current_match, 2);
    }

    #[test]
    fn search_box_render() {
        let mut state = SearchBoxState::new();
        state.activate();
        state.input_char('t');
        state.match_count = 5;
        state.current_match = 2;
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("⌕"));
        assert!(output.contains("t"));
        assert!(output.contains("3/5"));
    }

    #[test]
    fn search_box_matches_ts_placeholder_prefix_and_inverse_cursor() {
        let mut state = SearchBoxState::new();
        state.activate();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("⌕ Search…"));

        let ansi_renderer = crate::Renderer::new(
            crate::Viewport::new(60, 1).unwrap(),
            crate::RenderOptions::terminal(),
        );
        let output = ansi_renderer.render(&state.render());
        assert!(output.contains("\x1b[7mS\x1b[0m"));

        state.input_char('r');
        state.input_char('s');
        state.cursor = 1;
        let output = ansi_renderer.render(&state.render());
        assert!(output.contains("r\x1b[7ms\x1b[0m"));
    }

    #[test]
    fn handle_search_key_test() {
        let mut state = SearchBoxState::new();
        state.activate();
        let event = crate::KeyEvent {
            code: crate::KeyCode::Char('a'),
            modifiers: crate::KeyModifiers::default(),
            raw: String::new(),
        };
        assert!(handle_search_key(&mut state, &event));
        assert_eq!(state.query, "a");
    }
}
