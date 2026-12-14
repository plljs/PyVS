//! 键盘快捷键提示组件。
//!
//! 提供上下文相关的快捷键提示渲染。

use crate::{TextStyle, TuiColor, UiNode};

/// 快捷键定义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shortcut {
    /// 按键描述。
    pub key: String,
    /// 功能描述。
    pub description: String,
}

impl Shortcut {
    /// 创建快捷键。
    pub fn new(key: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            description: description.into(),
        }
    }
}

/// 快捷键提示状态。
#[derive(Debug, Clone, PartialEq)]
pub struct ShortcutHintState {
    /// 快捷键列表。
    pub shortcuts: Vec<Shortcut>,
    /// 是否显示。
    pub visible: bool,
    /// 显示模式。
    pub mode: HintMode,
}

/// 提示显示模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintMode {
    /// 内联显示（一行）。
    Inline,
    /// 列表显示。
    List,
    /// 底部栏。
    Bar,
}

impl ShortcutHintState {
    /// 创建快捷键提示。
    pub fn new(shortcuts: Vec<Shortcut>) -> Self {
        Self {
            shortcuts,
            visible: true,
            mode: HintMode::Bar,
        }
    }

    /// 设置显示模式。
    pub fn with_mode(mut self, mode: HintMode) -> Self {
        self.mode = mode;
        self
    }

    /// 切换可见性。
    pub fn toggle(&mut self) {
        self.visible = !self.visible;
    }

    /// 渲染。
    pub fn render(&self) -> UiNode {
        if !self.visible || self.shortcuts.is_empty() {
            return UiNode::EmptyLine;
        }

        match self.mode {
            HintMode::Inline => self.render_inline(),
            HintMode::List => self.render_list(),
            HintMode::Bar => self.render_bar(),
        }
    }

    /// 内联渲染。
    fn render_inline(&self) -> UiNode {
        let parts: Vec<UiNode> = self
            .shortcuts
            .iter()
            .flat_map(|s| {
                vec![
                    UiNode::styled_text(&s.key, TextStyle::color(TuiColor::Suggestion)),
                    UiNode::styled_text(format!(" {} ", s.description), TextStyle::dim()),
                ]
            })
            .collect();
        UiNode::row(parts)
    }

    /// 列表渲染。
    fn render_list(&self) -> UiNode {
        let mut rows = Vec::new();
        for shortcut in &self.shortcuts {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(
                    format!("{:<15}", shortcut.key),
                    TextStyle::color(TuiColor::Suggestion),
                ),
                UiNode::styled_text(&shortcut.description, TextStyle::default()),
            ]));
        }
        UiNode::column(rows)
    }

    /// 底部栏渲染。
    fn render_bar(&self) -> UiNode {
        let parts: Vec<UiNode> = self
            .shortcuts
            .iter()
            .flat_map(|s| {
                vec![
                    UiNode::styled_text(&s.key, TextStyle::color(TuiColor::Suggestion)),
                    UiNode::styled_text("=", TextStyle::dim()),
                    UiNode::styled_text(&s.description, TextStyle::dim()),
                    UiNode::styled_text("  ", TextStyle::default()),
                ]
            })
            .collect();
        UiNode::row(parts)
    }
}

/// 常用快捷键集。
pub fn common_shortcuts() -> Vec<Shortcut> {
    vec![
        Shortcut::new("Enter", "Submit"),
        Shortcut::new("Esc", "Cancel"),
        Shortcut::new("Ctrl+C", "Exit"),
        Shortcut::new("Ctrl+L", "Clear"),
        Shortcut::new("/", "Commands"),
    ]
}

/// REPL 模式快捷键。
pub fn repl_shortcuts() -> Vec<Shortcut> {
    vec![
        Shortcut::new("Enter", "Send"),
        Shortcut::new("Shift+Enter", "New line"),
        Shortcut::new("↑/↓", "History"),
        Shortcut::new("Tab", "Complete"),
        Shortcut::new("/", "Commands"),
        Shortcut::new("Ctrl+C", "Cancel"),
    ]
}

/// 导航模式快捷键。
pub fn navigation_shortcuts() -> Vec<Shortcut> {
    vec![
        Shortcut::new("j/k", "Navigate"),
        Shortcut::new("Space", "Select"),
        Shortcut::new("Enter", "Confirm"),
        Shortcut::new("g/G", "Top/Bottom"),
        Shortcut::new("Esc", "Cancel"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_new() {
        let s = Shortcut::new("Ctrl+C", "Exit");
        assert_eq!(s.key, "Ctrl+C");
        assert_eq!(s.description, "Exit");
    }

    #[test]
    fn shortcut_hint_new() {
        let state = ShortcutHintState::new(common_shortcuts());
        assert!(state.visible);
        assert_eq!(state.shortcuts.len(), 5);
    }

    #[test]
    fn shortcut_hint_toggle() {
        let mut state = ShortcutHintState::new(vec![]);
        assert!(state.visible);
        state.toggle();
        assert!(!state.visible);
    }

    #[test]
    fn shortcut_hint_render_bar() {
        let state = ShortcutHintState::new(common_shortcuts()).with_mode(HintMode::Bar);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 1).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Enter"));
        assert!(output.contains("Submit"));
    }

    #[test]
    fn shortcut_hint_render_list() {
        let state = ShortcutHintState::new(repl_shortcuts()).with_mode(HintMode::List);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(40, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Send"));
        assert!(output.contains("History"));
    }

    #[test]
    fn shortcut_hint_hidden() {
        let mut state = ShortcutHintState::new(common_shortcuts());
        state.toggle();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 2).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.trim().is_empty());
    }

    #[test]
    fn common_shortcuts_exist() {
        let shortcuts = common_shortcuts();
        assert!(shortcuts.iter().any(|s| s.key == "Enter"));
        assert!(shortcuts.iter().any(|s| s.key == "Ctrl+C"));
    }

    #[test]
    fn repl_shortcuts_exist() {
        let shortcuts = repl_shortcuts();
        assert!(shortcuts.iter().any(|s| s.key == "Tab"));
        assert!(shortcuts.iter().any(|s| s.key == "/"));
    }
}
