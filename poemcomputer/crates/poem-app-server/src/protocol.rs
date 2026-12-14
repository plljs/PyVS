//! app-server JSON-RPC 2.0 协议类型。
//!
//! 定义 stdio 传输上的请求/响应/通知消息结构，以及 `QueryEvent` 到
//! 通知参数的 wire 映射。协议对齐 Codex app-server 的语义：
//!
//! - client → server：`initialize`、`newSession`、`query`、`cancel`、`shutdown`
//! - server → client：`session/event` 通知（承载流式 QueryEvent）
//!
//! 所有消息以 newline-delimited JSON（每行一条完整 JSON 对象）编码，
//! 与 LSP 的 Content-Length 帧不同，采用更简单的行分隔，便于 stdio 管道调试。

use poem_config::McpServerConfig;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// JSON-RPC 版本常量。
pub const JSONRPC_VERSION: &str = "2.0";

/// JSON-RPC 请求 ID。支持字符串与数字两种形态，透传不丢失类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    /// 字符串 ID。
    String(String),
    /// 数字 ID。
    Number(i64),
}

impl RequestId {
    /// 转为稳定字符串表示。
    pub fn as_stable_string(&self) -> String {
        match self {
            Self::String(value) => value.clone(),
            Self::Number(value) => value.to_string(),
        }
    }
}

/// 从传输层解析出的入站消息。
///
/// 用 `untagged` 区分请求（含 id + method）与通知（仅 method）。
/// 响应由 server 单向发出，因此入站解析不覆盖 Response。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum IncomingMessage {
    /// 带 ID 的请求。
    Request(RpcRequest),
    /// 不带 ID 的通知。
    Notification(RpcNotification),
}

/// JSON-RPC 请求。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcRequest {
    /// 协议版本。
    pub jsonrpc: String,
    /// 请求 ID。
    pub id: RequestId,
    /// 方法名。
    pub method: String,
    /// 参数对象。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

/// JSON-RPC 通知（无响应）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcNotification {
    /// 协议版本。
    pub jsonrpc: String,
    /// 方法名。
    pub method: String,
    /// 参数对象。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
}

impl RpcNotification {
    /// 构造通知消息。
    pub fn new(method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            method: method.into(),
            params: Some(params),
        }
    }
}

/// JSON-RPC 错误对象。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcErrorObject {
    /// 错误码。遵循 JSON-RPC 保留区间。
    pub code: i64,
    /// 错误消息。
    pub message: String,
    /// 附加数据。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// 标准 JSON-RPC 错误码。
pub mod error_codes {
    /// 解析失败（非法 JSON）。
    pub const PARSE_ERROR: i64 = -32700;
    /// 非法请求对象。
    pub const INVALID_REQUEST: i64 = -32600;
    /// 方法不存在。
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// 参数非法。
    pub const INVALID_PARAMS: i64 = -32602;
    /// 内部错误。
    pub const INTERNAL_ERROR: i64 = -32603;
    /// 查询执行失败（server 定义的应用区间）。
    pub const QUERY_FAILED: i64 = -32000;
}

/// JSON-RPC 响应。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RpcResponse {
    /// 协议版本。
    pub jsonrpc: String,
    /// 对应请求 ID。
    pub id: RequestId,
    /// 成功结果。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    /// 错误对象。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcErrorObject>,
}

impl RpcResponse {
    /// 构造成功响应。
    pub fn ok(id: RequestId, result: Value) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    /// 构造错误响应。
    pub fn error(id: RequestId, code: i64, message: impl Into<String>) -> Self {
        Self {
            jsonrpc: JSONRPC_VERSION.to_string(),
            id,
            result: None,
            error: Some(RpcErrorObject {
                code,
                message: message.into(),
                data: None,
            }),
        }
    }
}

/// 本 server 说的线协议版本。
///
/// 与 `server_version`（crate 版本）是两回事：它只在**线上消息的形状发生不兼容变化**时才递增，
/// 新增可选字段、新增方法不递增。当前所有已有客户端都隐含是版本 1。
pub const PROTOCOL_VERSION: u32 = 1;

/// 没有携带版本字段的对端（旧客户端、旧 server）一律视为版本 1。
fn default_protocol_version() -> u32 {
    1
}

/// `initialize` 请求参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitializeParams {
    /// 客户端名称（用于日志）。
    #[serde(default)]
    pub client_name: Option<String>,
    /// 客户端版本。
    #[serde(default)]
    pub client_version: Option<String>,
    /// 客户端希望使用的线协议版本；缺省表示客户端不关心版本（视为 1）。
    ///
    /// server **不会**因为这里的值高于自己支持的版本而拒绝连接：它始终在响应里报告自己实际
    /// 使用的 `protocol_version`，由客户端决定降级还是断开。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<u32>,
}

/// `initialize` 响应结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InitializeResult {
    /// server 名称。
    pub server_name: String,
    /// server 版本。
    pub server_version: String,
    /// 本连接上 server 实际使用的线协议版本。
    ///
    /// 解析旧 server 的响应时缺省为 1，所以新客户端可以无条件读取它。
    #[serde(default = "default_protocol_version")]
    pub protocol_version: u32,
    /// 支持的协议方法列表，供客户端能力协商。
    pub methods: Vec<String>,
    /// Optional protocol capabilities. Clients must only send optional
    /// fields after the corresponding key is explicitly advertised.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capabilities: BTreeMap<String, bool>,
}

/// `newSession` 请求参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewSessionParams {
    /// 工作目录；缺省使用 server 启动目录。
    #[serde(default)]
    pub working_directory: Option<String>,
}

/// `newSession` 响应结果。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewSessionResult {
    /// 新建会话 ID。
    pub session_id: String,
}

/// `query` 请求参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryParams {
    /// 会话 ID；若省略则单独执行一次无状态查询。
    #[serde(default)]
    pub session_id: Option<String>,
    /// 用户 prompt。
    pub prompt: String,
    /// Host-composed system instructions. This remains separate from the
    /// user prompt all the way into the shared Rust runtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<String>,
    /// Optional inline images encoded as base64 data.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<QueryImage>,
    /// Optional model override supplied by a host such as OpenDesign.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Optional per-query MCP server overrides supplied by a host such as OpenDesign.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp_servers: Option<BTreeMap<String, McpServerConfig>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryImage {
    pub media_type: String,
    pub data: String,
}

/// `query` 响应结果（在所有流式事件发送完毕后返回）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryResult {
    /// 会话 ID。
    pub session_id: String,
    /// 助手最终文本。
    pub content: String,
    /// 助手消息 ID。
    pub message_id: String,
}

/// `cancel` 请求参数。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CancelParams {
    /// 目标会话 ID。
    pub session_id: String,
}

/// server → client `session/event` 通知参数。
///
/// 承载一条流式 `QueryEvent`，`event_type` 是稳定判别字段，
/// `payload` 是事件的结构化数据。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEventParams {
    /// 关联会话 ID。
    pub session_id: String,
    /// 事件类型（对应 `QueryEvent::event_type()`）。
    pub event_type: String,
    /// 事件数据。
    pub payload: Value,
}

/// server → client `session/event` 通知的 method 名。
pub const SESSION_EVENT_METHOD: &str = "session/event";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_id_roundtrips_string_and_number() {
        let s: RequestId = serde_json::from_str("\"abc\"").unwrap();
        assert_eq!(s, RequestId::String("abc".to_string()));
        assert_eq!(s.as_stable_string(), "abc");

        let n: RequestId = serde_json::from_str("42").unwrap();
        assert_eq!(n, RequestId::Number(42));
        assert_eq!(n.as_stable_string(), "42");
    }

    #[test]
    fn incoming_message_distinguishes_request_from_notification() {
        let req: IncomingMessage = serde_json::from_str(
            r#"{"jsonrpc":"2.0","id":1,"method":"query","params":{"prompt":"hi"}}"#,
        )
        .unwrap();
        assert!(matches!(req, IncomingMessage::Request(_)));

        let notif: IncomingMessage =
            serde_json::from_str(r#"{"jsonrpc":"2.0","method":"cancel","params":{}}"#).unwrap();
        assert!(matches!(notif, IncomingMessage::Notification(_)));
    }

    #[test]
    fn response_serializes_without_null_fields() {
        let ok = RpcResponse::ok(RequestId::Number(1), serde_json::json!({"x":1}));
        let text = serde_json::to_string(&ok).unwrap();
        assert!(text.contains("\"result\""));
        assert!(!text.contains("\"error\""));

        let err = RpcResponse::error(RequestId::Number(2), error_codes::METHOD_NOT_FOUND, "nope");
        let text = serde_json::to_string(&err).unwrap();
        assert!(text.contains("\"error\""));
        assert!(!text.contains("\"result\""));
    }

    #[test]
    fn query_params_allows_optional_session() {
        let with: QueryParams =
            serde_json::from_str(r#"{"session_id":"s1","prompt":"hi"}"#).unwrap();
        assert_eq!(with.session_id.as_deref(), Some("s1"));

        let without: QueryParams = serde_json::from_str(r#"{"prompt":"hi"}"#).unwrap();
        assert!(without.session_id.is_none());
    }

    #[test]
    fn query_params_accept_model_and_mcp_servers() {
        let params: QueryParams = serde_json::from_str(
            r#"{"prompt":"hi","model":"sonnet","mcp_servers":{"fs":{"type":"stdio","command":"node","args":["server.js"]}}}"#,
        ).unwrap();
        assert_eq!(params.model.as_deref(), Some("sonnet"));
        let servers = params.mcp_servers.unwrap();
        assert_eq!(servers["fs"].command.as_deref(), Some("node"));
    }
}
