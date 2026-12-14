//! 消息管理命令
//!
//! **接入状态：** 前端当前没有 `invoke` 这些命令（`get_messages` /
//! `add_message` / `update_message_status` / `clear_messages`）。它们保留给宿主
//! 或插件 API 使用；如果确定不再需要，可整模块删除并从 `app.rs` 的
//! `generate_handler!` 中移除。

use crate::GuiState;
use serde::{Deserialize, Serialize};
use tauri::State;

/// 消息信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub role: String,
    pub content: String,
    pub timestamp: i64,
    pub status: String,
    #[serde(default)]
    pub thinking: Option<String>,
    #[serde(default)]
    pub process_items: Vec<ProcessItem>,
    pub tool_use: Option<ToolResult>,
    #[serde(default)]
    pub tool_uses: Vec<ToolResult>,
    /// Plugin id when a plugin wrote this message; shown as a small label in the chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProcessItem {
    Text { text: String },
    Warning { text: String },
    Tool { tool: ToolResult },
}

/// 工具调用结果
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    #[serde(default)]
    pub tool_use_id: Option<String>,
    pub tool_name: String,
    pub result: serde_json::Value,
    pub success: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub input: Option<serde_json::Value>,
    #[serde(default)]
    pub progress: Vec<String>,
    #[serde(default)]
    pub images: Vec<String>,
}

/// 添加消息到当前会话
fn message_data(message: Message) -> poem_gui_core::session::MessageData {
    let msg_data = poem_gui_core::session::MessageData {
        is_meta: false,
        skill_context: Vec::new(),
        id: message.id,
        role: message.role,
        content_blocks: vec![poem_protocol::ContentBlock::Text {
            text: message.content.clone(),
        }],
        content: message.content,
        timestamp: message.timestamp,
        status: message.status,
        thinking: message.thinking,
        process_items: message
            .process_items
            .into_iter()
            .map(|item| match item {
                ProcessItem::Text { text } => {
                    poem_gui_core::session::ProcessItemData::Text { text }
                }
                ProcessItem::Warning { text } => {
                    poem_gui_core::session::ProcessItemData::Warning { text }
                }
                ProcessItem::Tool { tool } => poem_gui_core::session::ProcessItemData::Tool {
                    tool: poem_gui_core::session::ToolResultData {
                        tool_use_id: tool.tool_use_id,
                        tool_name: tool.tool_name,
                        result: tool.result,
                        success: tool.success,
                        error: tool.error,
                        status: tool.status,
                        input: tool.input,
                        progress: tool.progress,
                        images: tool.images,
                    },
                },
            })
            .collect(),
        tool_use: message
            .tool_use
            .map(|t| poem_gui_core::session::ToolResultData {
                tool_use_id: t.tool_use_id,
                tool_name: t.tool_name,
                result: t.result,
                success: t.success,
                error: t.error,
                status: t.status,
                input: t.input,
                progress: t.progress,
                images: t.images,
            }),
        tool_uses: message
            .tool_uses
            .into_iter()
            .map(|t| poem_gui_core::session::ToolResultData {
                tool_use_id: t.tool_use_id,
                tool_name: t.tool_name,
                result: t.result,
                success: t.success,
                error: t.error,
                status: t.status,
                input: t.input,
                progress: t.progress,
                images: t.images,
            })
            .collect(),
        source: message.source,
    };

    msg_data
}

/// 获取当前会话的所有消息
#[tauri::command]
pub fn get_messages(state: State<'_, GuiState>) -> Vec<Message> {
    super::session::session_messages_to_command_messages(
        state.runtime.session_handler.get_messages(),
    )
}

/// 清空消息
#[tauri::command]
pub fn clear_messages(session_id: String, state: State<'_, GuiState>) -> Result<(), String> {
    state
        .runtime
        .session_handler
        .clear_session_messages(&session_id)
}

/// 更新消息状态
#[tauri::command]
pub fn update_message_status(
    message_id: String,
    status: String,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    // 通过 session_handler 更新消息状态
    state
        .runtime
        .session_handler
        .update_message_status(&message_id, &status)
}

#[tauri::command]
pub fn add_message(message: Message, state: State<'_, GuiState>) -> Result<(), String> {
    state
        .runtime
        .session_handler
        .add_message(message_data(message))
}
/// Explicit parent session and stable IDs make retries idempotent, independent of tab focus.
#[tauri::command]
pub fn upsert_dispatch_messages(
    session_id: String,
    messages: Vec<Message>,
    state: State<'_, GuiState>,
) -> Result<(), String> {
    if messages.len() > 2
        || messages
            .iter()
            .any(|message| !matches!(message.role.as_str(), "user" | "assistant"))
    {
        return Err("invalid agent parent transcript batch".into());
    }
    state.runtime.session_handler.upsert_messages_to_session(
        &session_id,
        messages.into_iter().map(message_data).collect(),
    )
}
