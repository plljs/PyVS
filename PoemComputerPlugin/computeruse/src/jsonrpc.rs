//! JSON-RPC wire types for the MCP stdio loop. Self-contained copy so this plugin does not depend
//! on the host's `poem-mcp` crate.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// JSON-RPC 版本号。
const JSONRPC_VERSION: &str = "2.0";
/// MCP elicitation request 的候选 method。
///
/// 当前 TS SDK 通过 `ElicitRequestSchema` 注册，wire method 在不同 SDK 版本里可能
/// 使用 `elicitation/create` 或 `elicitation/request`，这里兼容两者以降低迁移风险。

/// JSON-RPC ID。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpJsonRpcId {
    /// 字符串 ID。
    String(String),
    /// 数字 ID。
    Number(i64),
}

impl McpJsonRpcId {
    /// 转换为稳定字符串。
    pub fn as_stable_string(&self) -> String {
        match self {
            Self::String(value) => value.clone(),
            Self::Number(value) => value.to_string(),
        }
    }
}

impl From<String> for McpJsonRpcId {
    /// 从字符串创建 ID。
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for McpJsonRpcId {
    /// 从字符串切片创建 ID。
    fn from(value: &str) -> Self {
        Self::String(value.to_string())
    }
}

impl From<i64> for McpJsonRpcId {
    /// 从数字创建 ID。
    fn from(value: i64) -> Self {
        Self::Number(value)
    }
}

/// 标准 JSON-RPC 消息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum McpJsonRpcMessage {
    /// 带 ID 的请求。
    Request(McpJsonRpcWireRequest),
    /// 不带 ID 的通知。
    Notification(McpJsonRpcWireNotification),
    /// 响应。
    Response(McpJsonRpcWireResponse),
}

/// 标准 JSON-RPC 请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpJsonRpcWireRequest {
    /// JSON-RPC 版本。
    pub jsonrpc: String,
    /// 请求 ID。
    pub id: McpJsonRpcId,
    /// 方法名。
    pub method: String,
    /// 参数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl McpJsonRpcWireRequest {
    /// 创建标准 JSON-RPC 请求。
    pub fn new(
        id: impl Into<McpJsonRpcId>,
        method: impl Into<String>,
        params: Option<Value>,
    ) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

/// 标准 JSON-RPC 通知。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpJsonRpcWireNotification {
    /// JSON-RPC 版本。
    pub jsonrpc: String,
    /// 方法名。
    pub method: String,
    /// 参数。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl McpJsonRpcWireNotification {
    /// 创建标准 JSON-RPC 通知。
    pub fn new(method: impl Into<String>, params: Option<Value>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            method: method.into(),
            params,
        }
    }
}

/// 标准 JSON-RPC 错误对象。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpJsonRpcErrorObject {
    /// 错误码。
    pub code: i64,
    /// 错误消息。
    pub message: String,
}

/// 标准 JSON-RPC 响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct McpJsonRpcWireResponse {
    /// JSON-RPC 版本。
    pub jsonrpc: String,
    /// 请求 ID。
    pub id: McpJsonRpcId,
    /// 结果。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// 错误。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<McpJsonRpcErrorObject>,
}

impl McpJsonRpcWireResponse {
    /// 创建成功响应。
    pub fn ok(id: impl Into<McpJsonRpcId>, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: id.into(),
            result: Some(result),
            error: None,
        }
    }

    /// 创建错误响应。
    pub fn error(id: impl Into<McpJsonRpcId>, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id: id.into(),
            result: None,
            error: Some(McpJsonRpcErrorObject {
                code,
                message: message.into(),
            }),
        }
    }
}

/// server-to-client JSON-RPC 分发结果。
#[derive(Debug, Clone, PartialEq)]
pub enum McpServerToClientDispatch {
    /// 产生了需要写回服务端的响应。
    Response(McpJsonRpcWireResponse),
    /// 通知已处理，不需要响应。
    NotificationHandled,
    /// method 不属于当前分发器。
    Unhandled,
}

