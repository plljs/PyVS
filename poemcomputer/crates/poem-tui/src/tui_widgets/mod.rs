//! TUI 组件模块。
//!
//! 提供可复用的 UI 组件，包括消息列表、输入框、状态栏、权限弹窗和任务列表。
//! 组件不持有状态，状态由外部管理。

pub mod messages;
pub mod permission_modal;
pub mod prompt_input;
pub mod status_bar;
pub mod task_list;
