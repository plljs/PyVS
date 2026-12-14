//! 事件系统

use crate::runtime::GuiRuntime;
use std::sync::Arc;

/// GUI 事件类型
#[derive(Debug, Clone)]
pub enum GuiEvent {
    /// 查询开始
    QueryStarted { session_id: String },
    /// 用户消息
    UserMessage { message_id: String, content: String },
    /// 助手消息
    AssistantMessage { message_id: String, content: String },
    /// 工具调用
    ToolCall {
        tool_name: String,
        parameters: serde_json::Value,
    },
    /// 权限请求
    PermissionRequest {
        request_id: String,
        tool_name: String,
        reason: String,
    },
    /// 查询完成
    QueryFinished { success: bool },
    /// 错误
    Error { message: String },
}

/// 事件发射器
pub struct EventEmitter {
    #[allow(dead_code)]
    runtime: Arc<GuiRuntime>,
}

impl EventEmitter {
    /// 创建事件发射器
    pub fn new(runtime: Arc<GuiRuntime>) -> Self {
        Self { runtime }
    }

    /// 发射事件
    pub fn emit(&self, event: GuiEvent) {
        tracing::debug!(event = ?event, "GUI event emitted");
    }

    /// 发射 JSON 格式事件（用于 Tauri）
    pub fn emit_json(&self, event_type: &str, data: serde_json::Value) {
        tracing::debug!(event_type, data = %data, "Tauri event emitted");
    }
}
