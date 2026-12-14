//! TUI 状态管理模块（V2）。
//!
//! 使用 action/reducer 模式管理应用状态，支持撤销操作。
//! 使用 V2 消息类型（MessageItemV2、MessageRoleV2、MessageBlockV2）。

use crate::messages_v2::{MessageBlockV2, MessageItemV2, MessageRoleV2};

/// 显示用消息（V2）。
///
/// 包装 `MessageItemV2`，提供简化的创建方法。
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayMessage {
    /// 内部 V2 消息项。
    pub item: MessageItemV2,
    /// 是否正在加载（流式输出中）。
    pub loading: bool,
}

impl DisplayMessage {
    /// 创建显示消息。
    ///
    /// `role` 是消息角色；`content` 是消息文本。
    pub fn new(role: MessageRoleV2, content: impl Into<String>) -> Self {
        Self {
            item: MessageItemV2::new(role, MessageBlockV2::Markdown(content.into())),
            loading: false,
        }
    }

    /// 创建用户消息。
    pub fn user(content: impl Into<String>) -> Self {
        Self::new(MessageRoleV2::User, content)
    }

    /// 创建助手消息。
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::new(MessageRoleV2::Assistant, content)
    }

    /// 创建系统消息。
    pub fn system(content: impl Into<String>) -> Self {
        Self::new(MessageRoleV2::System, content)
    }

    /// 创建工具消息。
    pub fn tool(content: impl Into<String>) -> Self {
        Self::new(MessageRoleV2::Tool, content)
    }

    /// 创建错误消息。
    pub fn error(content: impl Into<String>) -> Self {
        Self::new(MessageRoleV2::Error, content)
    }

    /// 创建加载中消息。
    pub fn loading(role: MessageRoleV2) -> Self {
        Self {
            item: MessageItemV2::new(role, MessageBlockV2::Markdown(String::new())),
            loading: true,
        }
    }

    /// 获取消息角色。
    pub fn role(&self) -> MessageRoleV2 {
        self.item.role
    }

    /// 获取消息内容。
    pub fn content(&self) -> &str {
        match &self.item.block {
            MessageBlockV2::Text(s) | MessageBlockV2::Markdown(s) => s,
            MessageBlockV2::Error(s) => s,
            MessageBlockV2::Thinking(s) => s,
            _ => "",
        }
    }
}

/// 权限请求。
#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    /// 请求 ID。
    pub id: String,
    /// 请求描述。
    pub description: String,
    /// 工具名称。
    pub tool_name: String,
    /// 请求参数。
    pub parameters: String,
}

/// 权限响应。
#[derive(Debug, Clone, PartialEq)]
pub enum PermissionResponse {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
    /// 始终允许。
    AlwaysAllow,
}

/// 任务信息。
#[derive(Debug, Clone, PartialEq)]
pub struct TaskInfo {
    /// 任务 ID。
    pub id: String,
    /// 任务标题。
    pub title: String,
    /// 任务状态。
    pub status: TaskStatus,
    /// 进度百分比。
    pub progress: Option<u8>,
}

/// 任务状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    /// 等待中。
    Pending,
    /// 运行中。
    Running,
    /// 已完成。
    Completed,
    /// 失败。
    Failed,
}

/// TUI 应用状态（V2）。
///
/// 管理 V2 消息列表、输入状态、加载状态等 UI 相关状态。
#[derive(Debug, Clone)]
pub struct TuiState {
    /// V2 消息列表。
    pub messages: Vec<DisplayMessage>,
    /// 当前输入文本。
    pub current_input: String,
    /// 光标位置。
    pub cursor_position: usize,
    /// 是否正在加载。
    pub is_loading: bool,
    /// 状态栏文本。
    pub status_text: String,
    /// 待处理的权限请求。
    pub pending_permission: Option<PermissionRequest>,
    /// 任务列表。
    pub tasks: Vec<TaskInfo>,
    /// 是否显示侧边栏。
    pub show_sidebar: bool,
    /// 滚动偏移。
    pub scroll_offset: usize,
}

impl Default for TuiState {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            current_input: String::new(),
            cursor_position: 0,
            is_loading: false,
            status_text: String::from("Ready"),
            pending_permission: None,
            tasks: Vec::new(),
            show_sidebar: false,
            scroll_offset: 0,
        }
    }
}

impl TuiState {
    /// 创建默认状态。
    pub fn new() -> Self {
        Self::default()
    }

    /// 获取 V2 消息项列表。
    pub fn message_items(&self) -> Vec<&MessageItemV2> {
        self.messages.iter().map(|dm| &dm.item).collect()
    }
}

/// 状态更新动作。
///
/// 定义所有可能的状态变更操作。
#[derive(Debug, Clone)]
pub enum StateAction {
    /// 添加消息（V2）。
    AddMessage(DisplayMessage),
    /// 更新输入文本。
    UpdateInput(String),
    /// 设置光标位置。
    SetCursor(usize),
    /// 设置加载状态。
    SetLoading(bool),
    /// 更新状态栏文本。
    UpdateStatus(String),
    /// 显示权限请求。
    ShowPermissionRequest(PermissionRequest),
    /// 响应权限请求。
    RespondPermission(PermissionResponse),
    /// 清空消息。
    ClearMessages,
    /// 切换侧边栏。
    ToggleSidebar,
    /// 设置滚动偏移。
    SetScrollOffset(usize),
    /// 滚动上移。
    ScrollUp(usize),
    /// 滚动下移。
    ScrollDown(usize),
    /// 添加任务。
    AddTask(TaskInfo),
    /// 更新任务状态。
    UpdateTaskStatus(String, TaskStatus),
    /// 移除任务。
    RemoveTask(String),
}

/// 状态管理器。
///
/// 管理 TUI 状态的更新和撤销历史。
pub struct StateManager {
    /// 当前状态。
    state: TuiState,
    /// 状态历史（用于撤销）。
    history: Vec<TuiState>,
    /// 最大历史数。
    max_history: usize,
}

impl StateManager {
    /// 创建状态管理器。
    ///
    /// `initial_state` 是初始状态；`max_history` 是最大撤销历史数。
    pub fn new(initial_state: TuiState, max_history: usize) -> Self {
        Self {
            state: initial_state,
            history: Vec::new(),
            max_history,
        }
    }

    /// 获取当前状态的只读引用。
    pub fn state(&self) -> &TuiState {
        &self.state
    }

    /// 更新状态。
    ///
    /// `action` 是状态变更动作；返回值表示更新是否成功。
    /// 更新前会保存当前状态到历史。
    pub fn update(&mut self, action: StateAction) -> bool {
        // 保存当前状态到历史
        self.push_history();

        match action {
            StateAction::AddMessage(msg) => {
                self.state.messages.push(msg);
                true
            }
            StateAction::UpdateInput(input) => {
                self.state.current_input = input;
                self.state.cursor_position = self.state.current_input.chars().count();
                true
            }
            StateAction::SetCursor(pos) => {
                let len = self.state.current_input.chars().count();
                self.state.cursor_position = pos.min(len);
                true
            }
            StateAction::SetLoading(loading) => {
                self.state.is_loading = loading;
                true
            }
            StateAction::UpdateStatus(status) => {
                self.state.status_text = status;
                true
            }
            StateAction::ShowPermissionRequest(request) => {
                self.state.pending_permission = Some(request);
                true
            }
            StateAction::RespondPermission(_response) => {
                self.state.pending_permission = None;
                true
            }
            StateAction::ClearMessages => {
                self.state.messages.clear();
                true
            }
            StateAction::ToggleSidebar => {
                self.state.show_sidebar = !self.state.show_sidebar;
                true
            }
            StateAction::SetScrollOffset(offset) => {
                self.state.scroll_offset = offset;
                true
            }
            StateAction::ScrollUp(n) => {
                self.state.scroll_offset = self.state.scroll_offset.saturating_add(n);
                true
            }
            StateAction::ScrollDown(n) => {
                self.state.scroll_offset = self.state.scroll_offset.saturating_sub(n);
                true
            }
            StateAction::AddTask(task) => {
                self.state.tasks.push(task);
                true
            }
            StateAction::UpdateTaskStatus(id, status) => {
                if let Some(task) = self.state.tasks.iter_mut().find(|t| t.id == id) {
                    task.status = status;
                    true
                } else {
                    false
                }
            }
            StateAction::RemoveTask(id) => {
                self.state.tasks.retain(|t| t.id != id);
                true
            }
        }
    }

    /// 撤销上一次状态变更。
    ///
    /// 返回值表示撤销是否成功。
    pub fn undo(&mut self) -> bool {
        if let Some(prev) = self.history.pop() {
            self.state = prev;
            true
        } else {
            false
        }
    }

    /// 是否可以撤销。
    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    /// 保存当前状态到历史。
    fn push_history(&mut self) {
        self.history.push(self.state.clone());
        if self.history.len() > self.max_history {
            self.history.remove(0);
        }
    }
}

impl Default for StateManager {
    fn default() -> Self {
        Self::new(TuiState::new(), 50)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 校验 DisplayMessage 创建。
    #[test]
    fn display_message_new() {
        let msg = DisplayMessage::new(MessageRoleV2::User, "hello");
        assert_eq!(msg.role(), MessageRoleV2::User);
        assert_eq!(msg.content(), "hello");
        assert!(!msg.loading);
    }

    /// 校验 DisplayMessage 快捷方法。
    #[test]
    fn display_message_shortcuts() {
        let user = DisplayMessage::user("user msg");
        assert_eq!(user.role(), MessageRoleV2::User);

        let assistant = DisplayMessage::assistant("assistant msg");
        assert_eq!(assistant.role(), MessageRoleV2::Assistant);

        let system = DisplayMessage::system("system msg");
        assert_eq!(system.role(), MessageRoleV2::System);

        let tool = DisplayMessage::tool("tool msg");
        assert_eq!(tool.role(), MessageRoleV2::Tool);

        let error = DisplayMessage::error("error msg");
        assert_eq!(error.role(), MessageRoleV2::Error);
    }

    /// 校验 DisplayMessage 加载状态。
    #[test]
    fn display_message_loading() {
        let msg = DisplayMessage::loading(MessageRoleV2::Assistant);
        assert!(msg.loading);
        assert!(msg.content().is_empty());
    }

    /// 校验 TuiState 默认值。
    #[test]
    fn tui_state_default() {
        let state = TuiState::new();
        assert!(state.messages.is_empty());
        assert!(state.current_input.is_empty());
        assert!(!state.is_loading);
        assert_eq!(state.status_text, "Ready");
        assert!(state.pending_permission.is_none());
    }

    /// 校验 StateManager 添加消息。
    #[test]
    fn state_manager_add_message() {
        let mut manager = StateManager::default();
        let msg = DisplayMessage::user("test");
        assert!(manager.update(StateAction::AddMessage(msg)));
        assert_eq!(manager.state().messages.len(), 1);
        assert_eq!(manager.state().messages[0].content(), "test");
    }

    /// 校验 StateManager 更新输入。
    #[test]
    fn state_manager_update_input() {
        let mut manager = StateManager::default();
        assert!(manager.update(StateAction::UpdateInput("hello".to_string())));
        assert_eq!(manager.state().current_input, "hello");
        assert_eq!(manager.state().cursor_position, 5);
    }

    /// 校验 StateManager 设置加载状态。
    #[test]
    fn state_manager_set_loading() {
        let mut manager = StateManager::default();
        assert!(manager.update(StateAction::SetLoading(true)));
        assert!(manager.state().is_loading);
    }

    /// 校验 StateManager 清空消息。
    #[test]
    fn state_manager_clear_messages() {
        let mut manager = StateManager::default();
        manager.update(StateAction::AddMessage(DisplayMessage::user("test")));
        assert_eq!(manager.state().messages.len(), 1);
        manager.update(StateAction::ClearMessages);
        assert!(manager.state().messages.is_empty());
    }

    /// 校验 StateManager 权限请求。
    #[test]
    fn state_manager_permission_request() {
        let mut manager = StateManager::default();
        let request = PermissionRequest {
            id: "req-1".to_string(),
            description: "读取文件".to_string(),
            tool_name: "read_file".to_string(),
            parameters: "/path/to/file".to_string(),
        };
        manager.update(StateAction::ShowPermissionRequest(request));
        assert!(manager.state().pending_permission.is_some());

        manager.update(StateAction::RespondPermission(PermissionResponse::Allow));
        assert!(manager.state().pending_permission.is_none());
    }

    /// 校验 StateManager 撤销操作。
    #[test]
    fn state_manager_undo() {
        let mut manager = StateManager::default();
        manager.update(StateAction::UpdateInput("first".to_string()));
        manager.update(StateAction::UpdateInput("second".to_string()));
        assert_eq!(manager.state().current_input, "second");
        assert!(manager.can_undo());

        assert!(manager.undo());
        assert_eq!(manager.state().current_input, "first");

        assert!(manager.undo());
        assert_eq!(manager.state().current_input, "");

        // 没有更多历史
        assert!(!manager.undo());
    }

    /// 校验 StateManager 最大历史限制。
    #[test]
    fn state_manager_max_history() {
        let mut manager = StateManager::new(TuiState::new(), 2);
        manager.update(StateAction::UpdateInput("1".to_string()));
        manager.update(StateAction::UpdateInput("2".to_string()));
        manager.update(StateAction::UpdateInput("3".to_string()));

        // 最大历史为 2，所以只能撤销两次
        assert!(manager.undo());
        assert!(manager.undo());
        assert!(!manager.undo());
    }

    /// 校验 StateManager 任务管理。
    #[test]
    fn state_manager_task_management() {
        let mut manager = StateManager::default();
        let task = TaskInfo {
            id: "task-1".to_string(),
            title: "测试任务".to_string(),
            status: TaskStatus::Pending,
            progress: None,
        };
        manager.update(StateAction::AddTask(task));
        assert_eq!(manager.state().tasks.len(), 1);

        manager.update(StateAction::UpdateTaskStatus(
            "task-1".to_string(),
            TaskStatus::Running,
        ));
        assert_eq!(manager.state().tasks[0].status, TaskStatus::Running);

        manager.update(StateAction::RemoveTask("task-1".to_string()));
        assert!(manager.state().tasks.is_empty());
    }

    /// 校验 StateManager 侧边栏切换。
    #[test]
    fn state_manager_toggle_sidebar() {
        let mut manager = StateManager::default();
        assert!(!manager.state().show_sidebar);
        manager.update(StateAction::ToggleSidebar);
        assert!(manager.state().show_sidebar);
        manager.update(StateAction::ToggleSidebar);
        assert!(!manager.state().show_sidebar);
    }

    /// 校验 StateManager 滚动操作。
    #[test]
    fn state_manager_scroll() {
        let mut manager = StateManager::default();
        manager.update(StateAction::ScrollUp(5));
        assert_eq!(manager.state().scroll_offset, 5);
        manager.update(StateAction::ScrollUp(3));
        assert_eq!(manager.state().scroll_offset, 8);
        manager.update(StateAction::ScrollDown(4));
        assert_eq!(manager.state().scroll_offset, 4);
        manager.update(StateAction::ScrollDown(10));
        assert_eq!(manager.state().scroll_offset, 0);
    }
}
