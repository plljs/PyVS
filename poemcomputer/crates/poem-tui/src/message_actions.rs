//! 消息操作菜单。
//!
//! 提供消息的复制、重试、编辑、删除等操作。

use crate::{TextStyle, TuiColor, UiNode};

/// 消息操作类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageAction {
    /// 复制消息内容。
    Copy,
    /// 复制为 Markdown。
    CopyMarkdown,
    /// 重试/重新生成。
    Retry,
    /// 编辑消息。
    Edit,
    /// 删除消息。
    Delete,
    /// 在编辑器中打开。
    OpenInEditor,
    /// 导出消息。
    Export,
    /// 查看原始内容。
    ViewRaw,
}

impl MessageAction {
    /// 返回显示标签。
    pub fn label(self) -> &'static str {
        match self {
            MessageAction::Copy => "Copy",
            MessageAction::CopyMarkdown => "Copy as Markdown",
            MessageAction::Retry => "Retry",
            MessageAction::Edit => "Edit",
            MessageAction::Delete => "Delete",
            MessageAction::OpenInEditor => "Open in Editor",
            MessageAction::Export => "Export",
            MessageAction::ViewRaw => "View Raw",
        }
    }

    /// 返回快捷键。
    pub fn keybinding(self) -> &'static str {
        match self {
            MessageAction::Copy => "c",
            MessageAction::CopyMarkdown => "C",
            MessageAction::Retry => "r",
            MessageAction::Edit => "e",
            MessageAction::Delete => "d",
            MessageAction::OpenInEditor => "o",
            MessageAction::Export => "x",
            MessageAction::ViewRaw => "v",
        }
    }

    /// 返回图标。
    pub fn icon(self) -> &'static str {
        match self {
            MessageAction::Copy => "📋",
            MessageAction::CopyMarkdown => "📝",
            MessageAction::Retry => "🔄",
            MessageAction::Edit => "✏️",
            MessageAction::Delete => "🗑️",
            MessageAction::OpenInEditor => "📂",
            MessageAction::Export => "📤",
            MessageAction::ViewRaw => "👁️",
        }
    }

    /// 返回描述。
    pub fn description(self) -> &'static str {
        match self {
            MessageAction::Copy => "Copy message text to clipboard",
            MessageAction::CopyMarkdown => "Copy as formatted Markdown",
            MessageAction::Retry => "Regenerate this response",
            MessageAction::Edit => "Edit and resend this message",
            MessageAction::Delete => "Remove this message",
            MessageAction::OpenInEditor => "Open in external editor",
            MessageAction::Export => "Export to file",
            MessageAction::ViewRaw => "View raw API response",
        }
    }
}

/// 消息角色（用于确定可用操作）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
    System,
}

/// 消息操作菜单状态。
#[derive(Debug, Clone, PartialEq)]
pub struct MessageActionsState {
    /// 可用操作列表。
    pub actions: Vec<MessageAction>,
    /// 当前选中索引。
    pub selected: usize,
    /// 是否打开。
    pub open: bool,
    /// 消息角色。
    pub role: MessageRole,
    /// 已执行的操作。
    pub executed: Option<MessageAction>,
    /// 消息 ID。
    pub message_id: String,
}

impl MessageActionsState {
    /// 创建消息操作菜单。
    pub fn new(message_id: impl Into<String>, role: MessageRole) -> Self {
        let actions = match role {
            MessageRole::User => vec![
                MessageAction::Copy,
                MessageAction::CopyMarkdown,
                MessageAction::Edit,
                MessageAction::Retry,
                MessageAction::Delete,
                MessageAction::Export,
            ],
            MessageRole::Assistant => vec![
                MessageAction::Copy,
                MessageAction::CopyMarkdown,
                MessageAction::Retry,
                MessageAction::OpenInEditor,
                MessageAction::ViewRaw,
                MessageAction::Export,
                MessageAction::Delete,
            ],
            MessageRole::System => vec![MessageAction::Copy, MessageAction::ViewRaw],
        };

        Self {
            actions,
            selected: 0,
            open: false,
            role,
            executed: None,
            message_id: message_id.into(),
        }
    }

    /// 打开菜单。
    pub fn open(&mut self) {
        self.open = true;
        self.selected = 0;
        self.executed = None;
    }

    /// 关闭菜单。
    pub fn close(&mut self) {
        self.open = false;
    }

    /// 向上移动。
    pub fn move_up(&mut self) {
        self.selected = self.selected.saturating_sub(1);
    }

    /// 向下移动。
    pub fn move_down(&mut self) {
        if self.selected + 1 < self.actions.len() {
            self.selected += 1;
        }
    }

    /// 执行选中操作。
    pub fn execute(&mut self) {
        if let Some(&action) = self.actions.get(self.selected) {
            self.executed = Some(action);
            self.open = false;
        }
    }

    /// 通过快捷键执行操作。
    pub fn execute_by_key(&mut self, ch: char) -> Option<MessageAction> {
        for &action in &self.actions {
            if action.keybinding() == ch.to_string() {
                self.executed = Some(action);
                self.open = false;
                return Some(action);
            }
        }
        None
    }

    /// 处理按键。
    pub fn apply_key(&mut self, event: &crate::KeyEvent) -> Option<MessageAction> {
        if !self.open {
            return None;
        }
        match event.code {
            crate::KeyCode::Escape => {
                self.close();
                None
            }
            crate::KeyCode::Up => {
                self.move_up();
                None
            }
            crate::KeyCode::Down => {
                self.move_down();
                None
            }
            crate::KeyCode::Enter => {
                self.execute();
                self.executed
            }
            crate::KeyCode::Char(ch) => self.execute_by_key(ch),
            _ => None,
        }
    }

    /// 渲染操作菜单。
    pub fn render(&self) -> UiNode {
        if !self.open {
            return UiNode::EmptyLine;
        }

        let mut rows = Vec::new();

        // 标题
        rows.push(UiNode::row(vec![
            UiNode::styled_text(poem_i18n::t("tui.text.e4555f035713"), TextStyle::bold()),
            UiNode::styled_text(
                format!(
                    " ({})",
                    match self.role {
                        MessageRole::User => "user",
                        MessageRole::Assistant => "assistant",
                        MessageRole::System => "system",
                    }
                ),
                TextStyle::dim(),
            ),
        ]));
        rows.push(UiNode::EmptyLine);

        // 操作列表
        for (i, &action) in self.actions.iter().enumerate() {
            let selected = i == self.selected;
            let prefix = if selected { "> " } else { "  " };
            let style = if selected {
                TextStyle::color(TuiColor::Suggestion)
            } else {
                TextStyle::default()
            };

            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, style.clone()),
                UiNode::styled_text(format!("{} ", action.icon()), style.clone()),
                UiNode::styled_text(poem_i18n::t_label(action.label()), style),
                UiNode::styled_text(format!("  {}", action.keybinding()), TextStyle::dim()),
            ]));

            // 选中时显示描述
            if selected {
                rows.push(UiNode::styled_text(
                    format!("    {}", action.description()),
                    TextStyle::dim(),
                ));
            }
        }

        rows.push(UiNode::EmptyLine);
        rows.push(UiNode::styled_text(
            poem_i18n::t("tui.text.36baa2e9db09"),
            TextStyle::dim(),
        ));

        UiNode::column(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_action_display() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(MessageAction::Copy.label(), "Copy");
        assert_eq!(MessageAction::Retry.keybinding(), "r");
        assert!(!MessageAction::Delete.description().is_empty());
    }

    #[test]
    fn message_actions_state_user() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = MessageActionsState::new("msg1", MessageRole::User);
        assert!(state.actions.contains(&MessageAction::Edit));
        assert!(state.actions.contains(&MessageAction::Retry));
    }

    #[test]
    fn message_actions_state_assistant() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = MessageActionsState::new("msg1", MessageRole::Assistant);
        assert!(state.actions.contains(&MessageAction::Retry));
        assert!(state.actions.contains(&MessageAction::ViewRaw));
    }

    #[test]
    fn message_actions_open_close() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageActionsState::new("msg1", MessageRole::User);
        state.open();
        assert!(state.open);
        state.close();
        assert!(!state.open);
    }

    #[test]
    fn message_actions_navigation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageActionsState::new("msg1", MessageRole::User);
        state.open();
        state.move_down();
        assert_eq!(state.selected, 1);
        state.move_up();
        assert_eq!(state.selected, 0);
    }

    #[test]
    fn message_actions_execute() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageActionsState::new("msg1", MessageRole::User);
        state.open();
        state.execute();
        assert_eq!(state.executed, Some(MessageAction::Copy));
        assert!(!state.open);
    }

    #[test]
    fn message_actions_key_shortcut() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageActionsState::new("msg1", MessageRole::Assistant);
        state.open();
        let result = state.execute_by_key('r');
        assert_eq!(result, Some(MessageAction::Retry));
    }

    #[test]
    fn message_actions_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessageActionsState::new("msg1", MessageRole::User);
        state.open();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(60, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());
        assert!(output.contains("Message Actions"));
        assert!(output.contains("Copy"));
        assert!(output.contains("Retry"));
    }
}
