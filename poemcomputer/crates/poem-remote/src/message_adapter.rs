//! SDK 消息适配器。
//!
//! 在 SDK 消息格式和内部消息格式之间转换。

/// SDK 消息类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SDKMessageType {
    /// 助手消息。
    Assistant,
    /// 用户消息。
    User,
    /// 结果消息。
    Result,
    /// 系统消息。
    System,
    /// 状态消息。
    Status,
    /// 工具进度消息。
    ToolProgress,
    /// 紧凑边界消息。
    CompactBoundary,
    /// 流事件。
    PartialAssistant,
    /// 控制请求。
    ControlRequest,
    /// 控制响应。
    ControlResponse,
    /// 控制取消请求。
    ControlCancelRequest,
}

/// SDK 消息。
///
/// 通用消息容器，对应 TypeScript 的 SDKMessage 联合类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SDKMessage {
    /// 消息类型。
    pub msg_type: SDKMessageType,
    /// 消息 UUID。
    pub uuid: Option<String>,
    /// 原始 JSON 负载。
    pub payload: String,
    /// 会话 ID（控制消息使用）。
    pub session_id: Option<String>,
}

impl SDKMessage {
    /// 创建 SDK 消息。
    pub fn new(msg_type: SDKMessageType, payload: impl Into<String>) -> Self {
        Self {
            msg_type,
            uuid: None,
            payload: payload.into(),
            session_id: None,
        }
    }

    /// 设置 UUID。
    pub fn with_uuid(mut self, uuid: impl Into<String>) -> Self {
        self.uuid = Some(uuid.into());
        self
    }

    /// 设置会话 ID。
    pub fn with_session_id(mut self, id: impl Into<String>) -> Self {
        self.session_id = Some(id.into());
        self
    }
}

/// 控制请求子类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SDKControlRequestSubtype {
    /// 初始化。
    Initialize,
    /// 设置模型。
    SetModel,
    /// 设置最大思考 token 数。
    SetMaxThinkingTokens,
    /// 设置权限模式。
    SetPermissionMode,
    /// 中断。
    Interrupt,
    /// 工具使用权限请求。
    CanUseTool,
    /// 未知子类型。
    Unknown(String),
}

impl SDKControlRequestSubtype {
    /// 从字符串解析。
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        match s {
            "initialize" => Self::Initialize,
            "set_model" => Self::SetModel,
            "set_max_thinking_tokens" => Self::SetMaxThinkingTokens,
            "set_permission_mode" => Self::SetPermissionMode,
            "interrupt" => Self::Interrupt,
            "can_use_tool" => Self::CanUseTool,
            other => Self::Unknown(other.to_string()),
        }
    }

    /// 转换为字符串。
    pub fn as_str(&self) -> &str {
        match self {
            Self::Initialize => "initialize",
            Self::SetModel => "set_model",
            Self::SetMaxThinkingTokens => "set_max_thinking_tokens",
            Self::SetPermissionMode => "set_permission_mode",
            Self::Interrupt => "interrupt",
            Self::CanUseTool => "can_use_tool",
            Self::Unknown(s) => s,
        }
    }
}

/// SDK 控制请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SDKControlRequest {
    /// 请求 ID。
    pub request_id: String,
    /// 请求子类型。
    pub subtype: SDKControlRequestSubtype,
    /// 工具名称（can_use_tool 使用）。
    pub tool_name: Option<String>,
    /// 工具使用 ID（can_use_tool 使用）。
    pub tool_use_id: Option<String>,
    /// 工具输入（can_use_tool 使用）。
    pub tool_input: Option<String>,
    /// 权限请求描述（can_use_tool 使用）。
    pub description: Option<String>,
    /// 权限建议（can_use_tool 使用，JSON 字符串）。
    pub permission_suggestions: Option<String>,
    /// 被阻塞路径（can_use_tool 使用）。
    pub blocked_path: Option<String>,
    /// 模型名称（set_model 使用）。
    pub model: Option<String>,
    /// 权限模式（set_permission_mode 使用）。
    pub permission_mode: Option<String>,
    /// 最大思考 token 数（set_max_thinking_tokens 使用）。
    pub max_thinking_tokens: Option<u64>,
    /// 原始 JSON 负载。
    pub raw_payload: String,
}

impl SDKControlRequest {
    /// 创建控制请求。
    pub fn new(request_id: impl Into<String>, subtype: SDKControlRequestSubtype) -> Self {
        Self {
            request_id: request_id.into(),
            subtype,
            tool_name: None,
            tool_use_id: None,
            tool_input: None,
            description: None,
            permission_suggestions: None,
            blocked_path: None,
            model: None,
            permission_mode: None,
            max_thinking_tokens: None,
            raw_payload: String::new(),
        }
    }

    /// 创建 can_use_tool 请求。
    pub fn can_use_tool(
        request_id: impl Into<String>,
        tool_name: impl Into<String>,
        tool_use_id: impl Into<String>,
    ) -> Self {
        Self {
            request_id: request_id.into(),
            subtype: SDKControlRequestSubtype::CanUseTool,
            tool_name: Some(tool_name.into()),
            tool_use_id: Some(tool_use_id.into()),
            tool_input: None,
            description: None,
            permission_suggestions: None,
            blocked_path: None,
            model: None,
            permission_mode: None,
            max_thinking_tokens: None,
            raw_payload: String::new(),
        }
    }
}

/// SDK 控制响应。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SDKControlResponse {
    /// 响应子类型（success 或 error）。
    pub subtype: String,
    /// 关联的请求 ID。
    pub request_id: String,
    /// 错误消息（error 时使用）。
    pub error: Option<String>,
    /// 响应数据。
    pub response_data: Option<String>,
    /// 会话 ID。
    pub session_id: Option<String>,
}

impl SDKControlResponse {
    /// 创建成功响应。
    pub fn success(request_id: impl Into<String>) -> Self {
        Self {
            subtype: "success".to_string(),
            request_id: request_id.into(),
            error: None,
            response_data: None,
            session_id: None,
        }
    }

    /// 创建带数据的成功响应。
    pub fn success_with_data(request_id: impl Into<String>, data: impl Into<String>) -> Self {
        Self {
            subtype: "success".to_string(),
            request_id: request_id.into(),
            error: None,
            response_data: Some(data.into()),
            session_id: None,
        }
    }

    /// 创建 initialize 成功响应。
    ///
    /// 这对齐 TS `handleServerControlRequest` 的最小能力集：远程 REPL 自己处理命令、
    /// 模型和账号信息，但服务器需要明确的能力对象完成初始化握手。
    pub fn initialize_success(request_id: impl Into<String>) -> Self {
        let data = serde_json::json!({
            "commands": [],
            "output_style": "normal",
            "available_output_styles": ["normal"],
            "models": [],
            "account": {},
            "pid": std::process::id(),
        });
        Self::success_with_data(request_id, data.to_string())
    }

    /// 创建错误响应。
    pub fn error(request_id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            subtype: "error".to_string(),
            request_id: request_id.into(),
            error: Some(error.into()),
            response_data: None,
            session_id: None,
        }
    }

    /// 设置会话 ID。
    pub fn with_session_id(mut self, id: impl Into<String>) -> Self {
        self.session_id = Some(id.into());
        self
    }

    /// 序列化为 JSON 字符串。
    pub fn to_json(&self) -> String {
        let mut response = serde_json::Map::new();
        response.insert(
            "subtype".to_string(),
            serde_json::Value::String(self.subtype.clone()),
        );
        response.insert(
            "request_id".to_string(),
            serde_json::Value::String(self.request_id.clone()),
        );
        if let Some(err) = &self.error {
            response.insert("error".to_string(), serde_json::Value::String(err.clone()));
        }
        if let Some(data) = &self.response_data {
            let data_value = serde_json::from_str::<serde_json::Value>(data)
                .unwrap_or_else(|_| serde_json::Value::String(data.clone()));
            response.insert("response".to_string(), data_value);
        }

        let mut root = serde_json::Map::new();
        root.insert(
            "type".to_string(),
            serde_json::Value::String("control_response".to_string()),
        );
        root.insert("response".to_string(), serde_json::Value::Object(response));
        if let Some(sid) = &self.session_id {
            root.insert(
                "session_id".to_string(),
                serde_json::Value::String(sid.clone()),
            );
        }
        serde_json::Value::Object(root).to_string()
    }
}

/// 转换后的消息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertedMessage {
    /// 内部消息。
    Message {
        /// 消息类型（assistant、user、system 等）。
        role: String,
        /// 消息内容。
        content: String,
        /// UUID。
        uuid: Option<String>,
        /// 时间戳。
        timestamp: Option<String>,
    },
    /// 流事件。
    StreamEvent {
        /// 事件数据。
        event_data: String,
    },
    /// 忽略的消息。
    Ignored,
}

/// SDK 消息适配器。
///
/// 将 SDK 消息转换为内部消息格式。
pub struct MessageAdapter;

impl MessageAdapter {
    /// 转换 SDK 消息为内部消息。
    pub fn convert(msg: &SDKMessage) -> ConvertedMessage {
        match msg.msg_type {
            SDKMessageType::Assistant => ConvertedMessage::Message {
                role: "assistant".to_string(),
                content: msg.payload.clone(),
                uuid: msg.uuid.clone(),
                timestamp: None,
            },
            SDKMessageType::User => ConvertedMessage::Message {
                role: "user".to_string(),
                content: msg.payload.clone(),
                uuid: msg.uuid.clone(),
                timestamp: None,
            },
            SDKMessageType::System => ConvertedMessage::Message {
                role: "system".to_string(),
                content: msg.payload.clone(),
                uuid: msg.uuid.clone(),
                timestamp: None,
            },
            SDKMessageType::Result => ConvertedMessage::Message {
                role: "system".to_string(),
                content: msg.payload.clone(),
                uuid: msg.uuid.clone(),
                timestamp: None,
            },
            SDKMessageType::Status => ConvertedMessage::Message {
                role: "system".to_string(),
                content: msg.payload.clone(),
                uuid: msg.uuid.clone(),
                timestamp: None,
            },
            SDKMessageType::PartialAssistant => ConvertedMessage::StreamEvent {
                event_data: msg.payload.clone(),
            },
            _ => ConvertedMessage::Ignored,
        }
    }

    /// 从 JSON 字符串解析 SDK 消息类型。
    pub fn parse_message_type(json: &str) -> Option<SDKMessageType> {
        // 简单的 JSON 解析：查找 "type":"..."
        let type_start = json.find("\"type\":\"")? + 8;
        let type_end = json[type_start..].find('"')? + type_start;
        let type_str = &json[type_start..type_end];
        Some(match type_str {
            "assistant" => SDKMessageType::Assistant,
            "user" => SDKMessageType::User,
            "result" => SDKMessageType::Result,
            "system" => SDKMessageType::System,
            "status" => SDKMessageType::Status,
            "tool_progress" => SDKMessageType::ToolProgress,
            "compact_boundary" => SDKMessageType::CompactBoundary,
            "partial_assistant" => SDKMessageType::PartialAssistant,
            "control_request" => SDKMessageType::ControlRequest,
            "control_response" => SDKMessageType::ControlResponse,
            "control_cancel_request" => SDKMessageType::ControlCancelRequest,
            _ => return None,
        })
    }

    /// 检查消息是否为 SDK 消息（非控制消息）。
    pub fn is_sdk_message(msg: &SDKMessage) -> bool {
        !matches!(
            msg.msg_type,
            SDKMessageType::ControlRequest
                | SDKMessageType::ControlResponse
                | SDKMessageType::ControlCancelRequest
        )
    }

    /// 检查消息是否为控制请求。
    pub fn is_control_request(msg: &SDKMessage) -> bool {
        matches!(msg.msg_type, SDKMessageType::ControlRequest)
    }

    /// 检查消息是否为控制响应。
    pub fn is_control_response(msg: &SDKMessage) -> bool {
        matches!(msg.msg_type, SDKMessageType::ControlResponse)
    }
}

/// JSON 字符串转义。
#[cfg(test)]
fn escape_json(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdk_message_new() {
        let msg = SDKMessage::new(SDKMessageType::Assistant, "hello");
        assert_eq!(msg.msg_type, SDKMessageType::Assistant);
        assert_eq!(msg.payload, "hello");
        assert!(msg.uuid.is_none());
    }

    #[test]
    fn sdk_message_with_uuid() {
        let msg = SDKMessage::new(SDKMessageType::User, "test")
            .with_uuid("uuid-123")
            .with_session_id("sess-1");
        assert_eq!(msg.uuid, Some("uuid-123".to_string()));
        assert_eq!(msg.session_id, Some("sess-1".to_string()));
    }

    #[test]
    fn control_request_subtypes() {
        assert_eq!(
            SDKControlRequestSubtype::from_str("initialize"),
            SDKControlRequestSubtype::Initialize
        );
        assert_eq!(
            SDKControlRequestSubtype::from_str("can_use_tool"),
            SDKControlRequestSubtype::CanUseTool
        );
        assert_eq!(
            SDKControlRequestSubtype::from_str("custom"),
            SDKControlRequestSubtype::Unknown("custom".to_string())
        );
    }

    #[test]
    fn control_request_can_use_tool() {
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        assert_eq!(req.request_id, "req-1");
        assert_eq!(req.subtype, SDKControlRequestSubtype::CanUseTool);
        assert_eq!(req.tool_name, Some("bash".to_string()));
        assert_eq!(req.tool_use_id, Some("tool-1".to_string()));
    }

    #[test]
    fn control_response_success() {
        let resp = SDKControlResponse::success("req-1");
        assert_eq!(resp.subtype, "success");
        assert_eq!(resp.request_id, "req-1");
        assert!(resp.error.is_none());
    }

    #[test]
    fn control_response_error() {
        let resp = SDKControlResponse::error("req-1", "denied");
        assert_eq!(resp.subtype, "error");
        assert_eq!(resp.error, Some("denied".to_string()));
    }

    #[test]
    fn control_response_to_json() {
        let resp = SDKControlResponse::success("req-1").with_session_id("sess-1");
        let json = resp.to_json();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["type"], "control_response");
        assert_eq!(value["response"]["request_id"], "req-1");
        assert_eq!(value["session_id"], "sess-1");
    }

    #[test]
    fn control_response_to_json_preserves_response_data() {
        let resp = SDKControlResponse::success_with_data(
            "req-1",
            r#"{"commands":[],"output_style":"normal"}"#,
        );
        let json = resp.to_json();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["response"]["request_id"], "req-1");
        assert_eq!(
            value["response"]["response"]["commands"],
            serde_json::json!([])
        );
        assert_eq!(value["response"]["response"]["output_style"], "normal");
    }

    #[test]
    fn control_response_initialize_success_includes_capabilities() {
        let resp = SDKControlResponse::initialize_success("req-init").with_session_id("sess-1");
        let json = resp.to_json();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(value["type"], "control_response");
        assert_eq!(value["session_id"], "sess-1");
        assert_eq!(value["response"]["subtype"], "success");
        assert_eq!(value["response"]["request_id"], "req-init");
        assert_eq!(
            value["response"]["response"]["commands"],
            serde_json::json!([])
        );
        assert_eq!(value["response"]["response"]["output_style"], "normal");
        assert_eq!(
            value["response"]["response"]["available_output_styles"],
            serde_json::json!(["normal"])
        );
        assert_eq!(
            value["response"]["response"]["models"],
            serde_json::json!([])
        );
        assert_eq!(
            value["response"]["response"]["account"],
            serde_json::json!({})
        );
        assert_eq!(
            value["response"]["response"]["pid"],
            serde_json::json!(std::process::id())
        );
    }

    #[test]
    fn convert_assistant_message() {
        let msg =
            SDKMessage::new(SDKMessageType::Assistant, "hello from assistant").with_uuid("u1");
        let converted = MessageAdapter::convert(&msg);
        match converted {
            ConvertedMessage::Message {
                role,
                content,
                uuid,
                ..
            } => {
                assert_eq!(role, "assistant");
                assert_eq!(content, "hello from assistant");
                assert_eq!(uuid, Some("u1".to_string()));
            }
            _ => panic!("expected Message"),
        }
    }

    #[test]
    fn convert_user_message() {
        let msg = SDKMessage::new(SDKMessageType::User, "user input");
        let converted = MessageAdapter::convert(&msg);
        match converted {
            ConvertedMessage::Message { role, .. } => {
                assert_eq!(role, "user");
            }
            _ => panic!("expected Message"),
        }
    }

    #[test]
    fn convert_stream_event() {
        let msg = SDKMessage::new(SDKMessageType::PartialAssistant, "stream data");
        let converted = MessageAdapter::convert(&msg);
        match converted {
            ConvertedMessage::StreamEvent { event_data } => {
                assert_eq!(event_data, "stream data");
            }
            _ => panic!("expected StreamEvent"),
        }
    }

    #[test]
    fn parse_message_type() {
        assert_eq!(
            MessageAdapter::parse_message_type(r#"{"type":"assistant"}"#),
            Some(SDKMessageType::Assistant)
        );
        assert_eq!(
            MessageAdapter::parse_message_type(r#"{"type":"control_request"}"#),
            Some(SDKMessageType::ControlRequest)
        );
        assert_eq!(
            MessageAdapter::parse_message_type(r#"{"type":"unknown"}"#),
            None
        );
    }

    #[test]
    fn is_sdk_message_check() {
        let sdk = SDKMessage::new(SDKMessageType::Assistant, "test");
        assert!(MessageAdapter::is_sdk_message(&sdk));

        let ctrl = SDKMessage::new(SDKMessageType::ControlRequest, "test");
        assert!(!MessageAdapter::is_sdk_message(&ctrl));
    }

    #[test]
    fn escape_json_basic() {
        assert_eq!(escape_json("hello"), "hello");
        assert_eq!(escape_json("a\"b"), "a\\\"b");
        assert_eq!(escape_json("a\nb"), "a\\nb");
    }
}
