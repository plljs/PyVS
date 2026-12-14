//! 标签页组件。
//!
//! 提供通用的标签页切换 UI。

use crate::{TextStyle, TuiColor, UiNode};

/// 标签页定义。
#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    /// 标签 ID。
    pub id: String,
    /// 显示标题。
    pub title: String,
    /// 图标（可选）。
    pub icon: Option<&'static str>,
    /// 徽章数量（可选）。
    pub badge: Option<usize>,
}

impl Tab {
    /// 创建标签。
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            icon: None,
            badge: None,
        }
    }

    /// 设置图标。
    pub fn with_icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    /// 设置徽章。
    pub fn with_badge(mut self, count: usize) -> Self {
        self.badge = Some(count);
        self
    }
}

/// 标签页状态。
#[derive(Debug, Clone, PartialEq)]
pub struct TabsState {
    /// 标签列表。
    pub tabs: Vec<Tab>,
    /// 当前选中索引。
    pub selected: usize,
    /// 样式。
    pub style: TabsStyle,
}

/// 标签页样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabsStyle {
    /// 下划线样式。
    Underline,
    /// 背景高亮。
    Highlight,
    /// 框线样式。
    Boxed,
}

impl TabsState {
    /// 创建标签页。
    pub fn new(tabs: Vec<Tab>) -> Self {
        Self {
            tabs,
            selected: 0,
            style: TabsStyle::Underline,
        }
    }

    /// 设置样式。
    pub fn with_style(mut self, style: TabsStyle) -> Self {
        self.style = style;
        self
    }

    /// 当前标签 ID。
    pub fn current_id(&self) -> Option<&str> {
        self.tabs.get(self.selected).map(|t| t.id.as_str())
    }

    /// 选择标签。
    pub fn select(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.selected = index;
        }
    }

    /// 按 ID 选择。
    pub fn select_by_id(&mut self, id: &str) {
        if let Some(idx) = self.tabs.iter().position(|t| t.id == id) {
            self.selected = idx;
        }
    }

    /// 向左切换。
    pub fn prev(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向右切换。
    pub fn next(&mut self) {
        if self.selected + 1 < self.tabs.len() {
            self.selected += 1;
        }
    }

    /// 渲染标签栏。
    pub fn render(&self) -> UiNode {
        let mut parts = Vec::new();

        for (i, tab) in self.tabs.iter().enumerate() {
            let selected = i == self.selected;

            let mut label = String::new();
            if let Some(icon) = tab.icon {
                label.push_str(icon);
                label.push(' ');
            }
            label.push_str(&tab.title);
            if let Some(badge) = tab.badge {
                label.push_str(&format!(" ({})", badge));
            }

            let style = match self.style {
                TabsStyle::Underline => {
                    if selected {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::dim()
                    }
                }
                TabsStyle::Highlight => {
                    if selected {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::default()
                    }
                }
                TabsStyle::Boxed => {
                    if selected {
                        TextStyle::color(TuiColor::Suggestion)
                    } else {
                        TextStyle::dim()
                    }
                }
            };

            let prefix = match self.style {
                TabsStyle::Boxed if selected => "[ ",
                TabsStyle::Boxed => "  ",
                _ => "",
            };
            let suffix = match self.style {
                TabsStyle::Boxed if selected => " ]",
                TabsStyle::Boxed => "  ",
                TabsStyle::Underline if selected => " ─",
                _ => "",
            };

            parts.push(UiNode::styled_text(prefix, style.clone()));
            parts.push(UiNode::styled_text(label, style));
            parts.push(UiNode::styled_text(suffix, TextStyle::dim()));

            if i + 1 < self.tabs.len() {
                parts.push(UiNode::styled_text("  ", TextStyle::default()));
            }
        }

        UiNode::row(parts)
    }
}

/// 处理标签页按键。
pub fn handle_tab_key(state: &mut TabsState, event: &crate::KeyEvent) -> bool {
    match event.code {
        crate::KeyCode::Left => {
            state.prev();
            true
        }
        crate::KeyCode::Right => {
            state.next();
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tabs() -> Vec<Tab> {
        vec![
            Tab::new("chat", "Chat").with_icon("💬"),
            Tab::new("tools", "Tools").with_badge(3),
            Tab::new("settings", "Settings"),
        ]
    }

    #[test]
    fn tab_new() {
        let tab = Tab::new("test", "Test").with_icon("🔧").with_badge(5);
        assert_eq!(tab.id, "test");
        assert_eq!(tab.icon, Some("🔧"));
        assert_eq!(tab.badge, Some(5));
    }

    #[test]
    fn tabs_state_new() {
        let state = TabsState::new(sample_tabs());
        assert_eq!(state.tabs.len(), 3);
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn tabs_navigation() {
        let mut state = TabsState::new(sample_tabs());
        state.next();
        assert_eq!(state.selected, 1);
        state.next();
        assert_eq!(state.selected, 2);
        state.prev();
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn tabs_select_by_id() {
        let mut state = TabsState::new(sample_tabs());
        state.select_by_id("settings");
        assert_eq!(state.selected, 2);
    }

    #[test]
    fn tabs_current_id() {
        let state = TabsState::new(sample_tabs());
        assert_eq!(state.current_id(), Some("chat"));
    }

    #[test]
    fn tabs_render() {
        let state = TabsState::new(sample_tabs());
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Chat"));
        assert!(output.contains("Tools"));
        assert!(output.contains("Settings"));
    }

    #[test]
    fn tabs_render_boxed() {
        let state = TabsState::new(sample_tabs()).with_style(TabsStyle::Boxed);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("["));
        assert!(output.contains("]"));
    }

    #[test]
    fn handle_tab_key_test() {
        let mut state = TabsState::new(sample_tabs());
        let event = crate::KeyEvent {
            code: crate::KeyCode::Right,
            modifiers: crate::KeyModifiers::default(),
            raw: String::new(),
        };
        assert!(handle_tab_key(&mut state, &event));
        assert_eq!(state.selected, 1);
    }
}
