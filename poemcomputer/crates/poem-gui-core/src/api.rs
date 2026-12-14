//! 共享的 GUI 响应 DTO。
//!
//! GUI 不再拥有独立的模型/工具循环。查询执行通过
//! `query::run_shared_core_query_with_callback` 路由，并委托给
//! `poem-cli::runtime`，使 GUI 与 TUI 共享相同的核心行为。

use poem_protocol::Message;

/// GUI API 调用的完整结果。
#[derive(Debug, Clone)]
pub struct ApiCallResponse {
    pub content: String,
    pub message: Message,
    pub tool_results: Vec<ExecutedToolResult>,
}

/// 已执行工具结果，用于 UI 展示和会话持久化。
#[derive(Debug, Clone)]
pub struct ExecutedToolResult {
    pub tool_use_id: String,
    pub tool_name: String,
    pub content: String,
    pub is_error: bool,
}
