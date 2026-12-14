//! 屏幕管理模块。
//!
//! 本模块对齐 TS `screens/`，提供屏幕管理、屏幕切换和各独立屏幕。

pub mod agent_management;
pub mod conversation;
pub mod file_picker;
pub mod global_search;
pub mod help;
pub mod history_search;
pub mod layout_enhanced;
pub mod mcp_management;
pub mod permission_confirm;
pub mod permission_panel;
pub mod settings;
pub mod task_management;

// ── 向后兼容导出 ──

pub use conversation::{
    DoctorState, ReplEntryState, ReplMessageLine, ReplRuntimeState, doctor_screen,
    render_repl_color_palette_like_ts, render_repl_ink_wrapping_like_ts,
    render_repl_keyboard_flow_like_ts, render_repl_streaming_state_like_ts, repl_entry_screen,
    repl_runtime_screen,
};

// ── 屏幕管理 ──

use crate::{KeyCode, KeyEvent, UiNode};

/// 屏幕 ID。
///
/// 枚举所有可切换的屏幕类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScreenId {
    /// 主对话屏幕。
    Conversation,
    /// 帮助屏幕。
    Help,
    /// 设置屏幕。
    Settings,
    /// 历史搜索屏幕。
    HistorySearch,
    /// 文件选择器。
    FilePicker,
    /// 全局搜索。
    GlobalSearch,
    /// 权限确认。
    PermissionConfirm,
    /// MCP 管理。
    McpManagement,
    /// 任务管理。
    TaskManagement,
    /// Agent 管理。
    AgentManagement,
    /// Doctor 诊断。
    Doctor,
}

impl ScreenId {
    /// 返回屏幕标题。
    pub fn title(self) -> &'static str {
        match self {
            ScreenId::Conversation => "Conversation",
            ScreenId::Help => "Help",
            ScreenId::Settings => "Settings",
            ScreenId::HistorySearch => "History Search",
            ScreenId::FilePicker => "File Picker",
            ScreenId::GlobalSearch => "Global Search",
            ScreenId::PermissionConfirm => "Permission",
            ScreenId::McpManagement => "MCP Servers",
            ScreenId::TaskManagement => "Tasks",
            ScreenId::AgentManagement => "Agents",
            ScreenId::Doctor => "Doctor",
        }
    }

    /// 是否为全屏覆盖（模态）。
    pub fn is_modal(self) -> bool {
        matches!(
            self,
            ScreenId::GlobalSearch
                | ScreenId::PermissionConfirm
                | ScreenId::FilePicker
                | ScreenId::HistorySearch
        )
    }
}

/// 屏幕栈动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenAction {
    /// 推入新屏幕（覆盖当前）。
    Push(ScreenId),
    /// 弹出当前屏幕（返回上一个）。
    Pop,
    /// 替换当前屏幕。
    Replace(ScreenId),
    /// 清空栈并设置根屏幕。
    Reset(ScreenId),
}

/// 屏幕管理器。
///
/// 维护屏幕栈，处理屏幕切换逻辑。
#[derive(Debug, Clone)]
pub struct ScreenManager {
    /// 屏幕栈（栈顶是当前活动屏幕）。
    stack: Vec<ScreenId>,
    /// 待处理的动作队列。
    pending: Vec<ScreenAction>,
}

impl ScreenManager {
    /// 创建屏幕管理器。
    ///
    /// `root` 是初始屏幕。
    pub fn new(root: ScreenId) -> Self {
        Self {
            stack: vec![root],
            pending: Vec::new(),
        }
    }

    /// 当前活动屏幕。
    pub fn current(&self) -> ScreenId {
        // `new` and `flush` maintain a non-empty root stack. Keep a
        // defensive fallback so malformed state cannot crash the TUI loop.
        self.stack.last().copied().unwrap_or(ScreenId::Conversation)
    }

    /// 当前屏幕栈深度。
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// 完整屏幕栈（从底到顶）。
    pub fn stack(&self) -> &[ScreenId] {
        &self.stack
    }

    /// 是否可以弹出（栈深度 > 1）。
    pub fn can_pop(&self) -> bool {
        self.stack.len() > 1
    }

    /// 调度一个屏幕动作。
    pub fn dispatch(&mut self, action: ScreenAction) {
        self.pending.push(action);
    }

    /// 推入屏幕。
    pub fn push(&mut self, screen: ScreenId) {
        self.dispatch(ScreenAction::Push(screen));
    }

    /// 弹出当前屏幕。
    pub fn pop(&mut self) {
        self.dispatch(ScreenAction::Pop);
    }

    /// 替换当前屏幕。
    pub fn replace(&mut self, screen: ScreenId) {
        self.dispatch(ScreenAction::Replace(screen));
    }

    /// 应用所有待处理的动作。
    pub fn flush(&mut self) {
        for action in self.pending.drain(..) {
            match action {
                ScreenAction::Push(id) => {
                    self.stack.push(id);
                }
                ScreenAction::Pop => {
                    if self.stack.len() > 1 {
                        self.stack.pop();
                    }
                }
                ScreenAction::Replace(id) => {
                    if let Some(last) = self.stack.last_mut() {
                        *last = id;
                    }
                }
                ScreenAction::Reset(id) => {
                    self.stack.clear();
                    self.stack.push(id);
                }
            }
        }
    }

    /// 处理按键事件，返回是否已消费。
    ///
    /// 默认行为：Escape 弹出当前屏幕（如果可弹出）。
    pub fn handle_key(&mut self, event: &KeyEvent) -> bool {
        if event.code == KeyCode::Escape && self.can_pop() {
            self.pop();
            self.flush();
            return true;
        }
        false
    }

    /// 渲染屏幕标题栏。
    pub fn render_title_bar(&self) -> UiNode {
        let current = self.current();
        let breadcrumbs: Vec<String> = self.stack.iter().map(|id| id.title().to_string()).collect();

        use crate::TextStyle;
        let title = UiNode::styled_text(current.title(), TextStyle::bold());
        if self.stack.len() > 1 {
            let path = breadcrumbs.join(" > ");
            UiNode::row(vec![
                title,
                UiNode::text("  "),
                UiNode::styled_text(path, TextStyle::dim()),
            ])
        } else {
            title
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_manager_initial_state() {
        let sm = ScreenManager::new(ScreenId::Conversation);
        assert_eq!(sm.current(), ScreenId::Conversation);
        assert_eq!(sm.depth(), 1);
        assert!(!sm.can_pop());
    }

    #[test]
    fn screen_manager_push_pop() {
        let mut sm = ScreenManager::new(ScreenId::Conversation);
        sm.push(ScreenId::Settings);
        sm.flush();
        assert_eq!(sm.current(), ScreenId::Settings);
        assert_eq!(sm.depth(), 2);
        assert!(sm.can_pop());

        sm.pop();
        sm.flush();
        assert_eq!(sm.current(), ScreenId::Conversation);
        assert_eq!(sm.depth(), 1);
    }

    #[test]
    fn screen_manager_replace() {
        let mut sm = ScreenManager::new(ScreenId::Conversation);
        sm.push(ScreenId::Help);
        sm.flush();
        assert_eq!(sm.depth(), 2);

        sm.replace(ScreenId::Settings);
        sm.flush();
        assert_eq!(sm.current(), ScreenId::Settings);
        assert_eq!(sm.depth(), 2); // 栈深度不变
    }

    #[test]
    fn screen_manager_reset() {
        let mut sm = ScreenManager::new(ScreenId::Conversation);
        sm.push(ScreenId::Help);
        sm.push(ScreenId::Settings);
        sm.flush();
        assert_eq!(sm.depth(), 3);

        sm.dispatch(ScreenAction::Reset(ScreenId::McpManagement));
        sm.flush();
        assert_eq!(sm.current(), ScreenId::McpManagement);
        assert_eq!(sm.depth(), 1);
    }

    #[test]
    fn screen_manager_cannot_pop_root() {
        let mut sm = ScreenManager::new(ScreenId::Conversation);
        sm.pop();
        sm.flush();
        assert_eq!(sm.current(), ScreenId::Conversation);
        assert_eq!(sm.depth(), 1);
    }

    #[test]
    fn screen_manager_handle_key_escape() {
        let mut sm = ScreenManager::new(ScreenId::Conversation);
        sm.push(ScreenId::Settings);
        sm.flush();

        let handled = sm.handle_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(handled);
        assert_eq!(sm.current(), ScreenId::Conversation);
    }

    #[test]
    fn screen_manager_handle_key_escape_root_ignored() {
        let mut sm = ScreenManager::new(ScreenId::Conversation);
        let handled = sm.handle_key(&KeyEvent::plain(KeyCode::Escape));
        assert!(!handled);
        assert_eq!(sm.current(), ScreenId::Conversation);
    }

    #[test]
    fn screen_id_titles() {
        assert_eq!(ScreenId::Conversation.title(), "Conversation");
        assert_eq!(ScreenId::Settings.title(), "Settings");
        assert_eq!(ScreenId::McpManagement.title(), "MCP Servers");
    }

    #[test]
    fn screen_id_is_modal() {
        assert!(ScreenId::GlobalSearch.is_modal());
        assert!(ScreenId::PermissionConfirm.is_modal());
        assert!(ScreenId::FilePicker.is_modal());
        assert!(ScreenId::HistorySearch.is_modal());
        assert!(!ScreenId::Conversation.is_modal());
        assert!(!ScreenId::Settings.is_modal());
    }

    #[test]
    fn screen_manager_render_title_bar() {
        let mut sm = ScreenManager::new(ScreenId::Conversation);
        sm.push(ScreenId::Settings);
        sm.flush();

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 3).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&sm.render_title_bar());
        assert!(output.contains("Settings"));
        assert!(output.contains("Conversation"));
    }

    #[test]
    fn multiple_push_flush_order() {
        let mut sm = ScreenManager::new(ScreenId::Conversation);
        sm.push(ScreenId::Help);
        sm.push(ScreenId::Settings);
        sm.push(ScreenId::McpManagement);
        sm.flush();
        assert_eq!(sm.current(), ScreenId::McpManagement);
        assert_eq!(sm.depth(), 4);

        sm.pop();
        sm.flush();
        assert_eq!(sm.current(), ScreenId::Settings);

        sm.pop();
        sm.flush();
        assert_eq!(sm.current(), ScreenId::Help);
    }
}
