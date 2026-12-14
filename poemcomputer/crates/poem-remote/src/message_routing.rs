//! 消息路由和分发。
//!
//! 实现入站消息解析、路由、UUID 去重和控制请求处理。

use crate::message_adapter::{
    SDKControlRequest, SDKControlRequestSubtype, SDKControlResponse, SDKMessage, SDKMessageType,
};
use crate::transport::WebSocketLikeTransport;
use poem_i18n::t_with_params;
use serde_json::Value;
use std::collections::VecDeque;
use std::time::Duration;

/// 有界 UUID 集合。
///
/// 用于去重：保存最近的 UUID，超过容量时移除最旧的。
#[derive(Debug, Clone)]
pub struct BoundedUUIDSet {
    /// 最大容量。
    pub limit: usize,
    entries: VecDeque<String>,
}

impl BoundedUUIDSet {
    /// 创建有界 UUID 集合。
    pub fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            entries: VecDeque::new(),
        }
    }

    /// 添加 UUID。
    pub fn add(&mut self, uuid: impl Into<String>) {
        let uuid = uuid.into();
        if self.entries.contains(&uuid) {
            return;
        }
        if self.entries.len() >= self.limit {
            self.entries.pop_front();
        }
        self.entries.push_back(uuid);
    }

    /// 检查是否包含 UUID。
    pub fn has(&self, uuid: &str) -> bool {
        self.entries.contains(&uuid.to_string())
    }

    /// 当前大小。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 路由动作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutingAction {
    /// 转发用户消息。
    ForwardUserMessage(SDKMessage),
    /// 转发助手消息。
    ForwardAssistantMessage(SDKMessage),
    /// 转发系统消息。
    ForwardSystemMessage(SDKMessage),
    /// 处理控制请求。
    HandleControlRequest(SDKControlRequest),
    /// 处理控制响应。
    HandleControlResponse(SDKControlResponse),
    /// 忽略（去重或非用户消息）。
    Ignored,
    /// 解析失败。
    ParseError(String),
}

/// 路由结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutingResult {
    /// 路由动作。
    pub action: RoutingAction,
    /// 是否为回声（自己发送的消息）。
    pub is_echo: bool,
    /// 是否为重复投递。
    pub is_redelivery: bool,
}

/// 入站路由器配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IngressRouterConfig {
    /// 是否仅出站模式（拒绝所有可变控制请求）。
    pub outbound_only: bool,
    /// UUID 去重集合容量。
    pub uuid_set_limit: usize,
    /// 会话 ID。
    pub session_id: String,
}

impl Default for IngressRouterConfig {
    fn default() -> Self {
        Self {
            outbound_only: false,
            uuid_set_limit: 1000,
            session_id: String::new(),
        }
    }
}

/// 入站路由器。
///
/// 解析入站消息并路由到适当的处理器。
pub struct IngressRouter {
    /// 配置。
    pub config: IngressRouterConfig,
    /// 已发送消息的 UUID 集合（用于回声检测）。
    recent_posted: BoundedUUIDSet,
    /// 已接收消息的 UUID 集合（用于重复投递检测）。
    recent_inbound: BoundedUUIDSet,
}

impl IngressRouter {
    /// 创建入站路由器。
    pub fn new(config: IngressRouterConfig) -> Self {
        let limit = config.uuid_set_limit;
        Self {
            config,
            recent_posted: BoundedUUIDSet::new(limit),
            recent_inbound: BoundedUUIDSet::new(limit),
        }
    }

    /// 记录已发送消息的 UUID（用于回声检测）。
    pub fn record_posted(&mut self, uuid: impl Into<String>) {
        self.recent_posted.add(uuid);
    }

    /// 路由入站消息。
    ///
    /// `data` 是原始 JSON 字符串。
    pub fn route(&mut self, data: &str) -> RoutingResult {
        let parsed = match serde_json::from_str::<Value>(data) {
            Ok(value) => value,
            Err(error) => {
                return RoutingResult {
                    action: RoutingAction::ParseError(t_with_params(
                        "remote.cannotParseMessage",
                        &[("error", &error.to_string())],
                    )),
                    is_echo: false,
                    is_redelivery: false,
                };
            }
        };

        // 尝试解析消息类型
        let msg_type = match parsed.get("type").and_then(Value::as_str) {
            Some(t) => match sdk_message_type_from_str(t) {
                Some(msg_type) => msg_type,
                None => {
                    return RoutingResult {
                        action: RoutingAction::ParseError(t_with_params(
                            "remote.unknownMessageType",
                            &[("type", t)],
                        )),
                        is_echo: false,
                        is_redelivery: false,
                    };
                }
            },
            None => {
                return RoutingResult {
                    action: RoutingAction::ParseError(t_with_params(
                        "remote.missingMessageType",
                        &[],
                    )),
                    is_echo: false,
                    is_redelivery: false,
                };
            }
        };

        // 处理控制响应
        if msg_type == SDKMessageType::ControlResponse {
            let response = parsed.get("response");
            let request_id = control_request_id(response.unwrap_or(&parsed)).unwrap_or_default();
            let subtype = response
                .and_then(|value| value.get("subtype"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let error = response
                .and_then(|value| value.get("error"))
                .and_then(Value::as_str)
                .map(ToString::to_string);
            return RoutingResult {
                action: RoutingAction::HandleControlResponse(SDKControlResponse {
                    subtype,
                    request_id,
                    error,
                    response_data: None,
                    session_id: json_string_field(&parsed, "session_id"),
                }),
                is_echo: false,
                is_redelivery: false,
            };
        }

        // 处理控制请求
        if msg_type == SDKMessageType::ControlRequest {
            let request = parsed.get("request");
            let request_id = control_request_id(&parsed).unwrap_or_default();
            let subtype_str = request
                .and_then(|value| value.get("subtype"))
                .and_then(Value::as_str)
                .unwrap_or_default();
            let subtype = SDKControlRequestSubtype::from_str(subtype_str);

            let mut req = SDKControlRequest::new(&request_id, subtype.clone());
            req.raw_payload = data.to_string();

            // 提取 can_use_tool 字段
            if subtype == SDKControlRequestSubtype::CanUseTool
                && let Some(request) = request
            {
                req.tool_name = json_string_field(request, "tool_name");
                req.tool_use_id = json_string_field(request, "tool_use_id");
                req.tool_input = request
                    .get("input")
                    .or_else(|| request.get("tool_input"))
                    .map(json_value_to_payload_string);
                req.description = json_string_field(request, "description");
                req.permission_suggestions = request
                    .get("permissionSuggestions")
                    .or_else(|| request.get("permission_suggestions"))
                    .map(json_value_to_payload_string);
                req.blocked_path = json_string_field(request, "blockedPath")
                    .or_else(|| json_string_field(request, "blocked_path"));
            }

            // 提取 set_model 字段
            if subtype == SDKControlRequestSubtype::SetModel {
                req.model = request.and_then(|value| json_string_field(value, "model"));
            }

            if subtype == SDKControlRequestSubtype::SetPermissionMode {
                req.permission_mode = request.and_then(|value| json_string_field(value, "mode"));
            }

            if subtype == SDKControlRequestSubtype::SetMaxThinkingTokens {
                req.max_thinking_tokens = request
                    .and_then(|value| value.get("max_thinking_tokens"))
                    .and_then(Value::as_u64);
            }

            // 仅出站模式：拒绝可变请求
            if self.config.outbound_only && subtype != SDKControlRequestSubtype::Initialize {
                return RoutingResult {
                    action: RoutingAction::HandleControlRequest(req),
                    is_echo: false,
                    is_redelivery: false,
                };
            }

            return RoutingResult {
                action: RoutingAction::HandleControlRequest(req),
                is_echo: false,
                is_redelivery: false,
            };
        }

        // 提取 UUID 用于去重
        let uuid = json_string_field(&parsed, "uuid");

        // 回声检测
        if let Some(ref u) = uuid
            && self.recent_posted.has(u)
        {
            return RoutingResult {
                action: RoutingAction::Ignored,
                is_echo: true,
                is_redelivery: false,
            };
        }

        // 重复投递检测
        if let Some(ref u) = uuid
            && self.recent_inbound.has(u)
        {
            return RoutingResult {
                action: RoutingAction::Ignored,
                is_echo: false,
                is_redelivery: true,
            };
        }

        // 记录入站 UUID
        if let Some(ref u) = uuid {
            self.recent_inbound.add(u);
        }

        // 创建 SDK 消息
        let sdk_msg = SDKMessage::new(msg_type.clone(), data);
        let sdk_msg = if let Some(u) = uuid {
            sdk_msg.with_uuid(u)
        } else {
            sdk_msg
        };

        // 根据消息类型路由
        let action = match msg_type {
            SDKMessageType::User => RoutingAction::ForwardUserMessage(sdk_msg),
            SDKMessageType::Assistant | SDKMessageType::PartialAssistant => {
                RoutingAction::ForwardAssistantMessage(sdk_msg)
            }
            SDKMessageType::System
            | SDKMessageType::Result
            | SDKMessageType::Status
            | SDKMessageType::ToolProgress
            | SDKMessageType::CompactBoundary => RoutingAction::ForwardSystemMessage(sdk_msg),
            _ => RoutingAction::Ignored,
        };

        RoutingResult {
            action,
            is_echo: false,
            is_redelivery: false,
        }
    }

    /// 生成控制响应 JSON。
    pub fn make_control_response(
        &self,
        request_id: &str,
        success: bool,
        error: Option<&str>,
    ) -> String {
        let resp = if success {
            SDKControlResponse::success(request_id).with_session_id(&self.config.session_id)
        } else {
            SDKControlResponse::error(request_id, error.unwrap_or("unknown error"))
                .with_session_id(&self.config.session_id)
        };
        resp.to_json()
    }

    /// 通过传输发送控制响应。
    pub fn send_control_response(
        &self,
        transport: &mut WebSocketLikeTransport,
        request_id: &str,
        success: bool,
        error: Option<&str>,
    ) -> Result<(), crate::RemoteError> {
        let json = self.make_control_response(request_id, success, error);
        let frame = crate::transport::TransportFrame::new("control", json, false)?;
        transport.send(frame, false, Duration::from_secs(5))
    }
}

fn sdk_message_type_from_str(type_str: &str) -> Option<SDKMessageType> {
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

fn json_string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(ToString::to_string)
}

fn control_request_id(value: &Value) -> Option<String> {
    json_string_field(value, "request_id").or_else(|| json_string_field(value, "requestId"))
}

fn json_value_to_payload_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        _ => value.to_string(),
    }
}

/// 从 JSON 字符串提取顶层字符串字段。
#[cfg(test)]
fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let pattern = format!("\"{}\":\"", key);
    let start = json.find(&pattern)? + pattern.len();
    let end = json[start..].find('"')? + start;
    Some(json[start..end].to_string())
}

/// 从 JSON 字符串提取嵌套对象中的字符串字段。
#[cfg(test)]
fn extract_nested_json_string(json: &str, parent: &str, key: &str) -> Option<String> {
    let parent_pattern = format!("\"{}\":{{", parent);
    let parent_start = json.find(&parent_pattern)? + parent_pattern.len();
    let parent_slice = &json[parent_start..];
    let pattern = format!("\"{}\":\"", key);
    let start = parent_slice.find(&pattern)? + pattern.len();
    let end = parent_slice[start..].find('"')? + start;
    Some(parent_slice[start..end].to_string())
}

/// 标题文本提取。
///
/// 从消息内容中提取适合做标题的文本。
pub fn extract_title_text(content: &str) -> Option<String> {
    // 去除显示标签
    let clean = strip_display_tags(content);
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        None
    } else {
        // 截取前 80 个字符
        let title = if trimmed.len() > 80 {
            format!("{}...", &trimmed[..77])
        } else {
            trimmed.to_string()
        };
        Some(title)
    }
}

/// 去除显示标签（如 <ide_opened_file> 等）。
fn strip_display_tags(text: &str) -> String {
    let mut result = String::new();
    let mut in_tag = false;
    for ch in text.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' && in_tag {
            in_tag = false;
        } else if !in_tag {
            result.push(ch);
        }
    }
    result
}

/// 检查消息是否为可桥接消息。
pub fn is_eligible_bridge_message(msg_type: &str) -> bool {
    matches!(msg_type, "user" | "assistant" | "system")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_uuid_set_basic() {
        let mut set = BoundedUUIDSet::new(3);
        set.add("a");
        set.add("b");
        set.add("c");
        assert!(set.has("a"));
        assert!(set.has("b"));
        assert!(set.has("c"));
        assert_eq!(set.len(), 3);

        // 添加第四个，最旧的被移除
        set.add("d");
        assert!(!set.has("a"));
        assert!(set.has("d"));
        assert_eq!(set.len(), 3);
    }

    #[test]
    fn bounded_uuid_set_dedup() {
        let mut set = BoundedUUIDSet::new(3);
        set.add("a");
        set.add("a");
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn router_forward_user_message() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json = r#"{"type":"user","uuid":"u1","message":{"content":"hello"}}"#;
        let result = router.route(json);
        assert!(matches!(
            result.action,
            RoutingAction::ForwardUserMessage(_)
        ));
        assert!(!result.is_echo);
        assert!(!result.is_redelivery);
    }

    #[test]
    fn router_detects_echo() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        router.record_posted("u1");
        let json = r#"{"type":"user","uuid":"u1","message":{"content":"hello"}}"#;
        let result = router.route(json);
        assert!(result.is_echo);
        assert!(matches!(result.action, RoutingAction::Ignored));
    }

    #[test]
    fn router_detects_redelivery() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json = r#"{"type":"user","uuid":"u1","message":{"content":"hello"}}"#;
        router.route(json);
        let result = router.route(json);
        assert!(result.is_redelivery);
        assert!(matches!(result.action, RoutingAction::Ignored));
    }

    #[test]
    fn router_handles_control_request() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json =
            r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"initialize"}}"#;
        let result = router.route(json);
        match result.action {
            RoutingAction::HandleControlRequest(req) => {
                assert_eq!(req.request_id, "req-1");
                assert_eq!(req.subtype, SDKControlRequestSubtype::Initialize);
            }
            _ => panic!("expected HandleControlRequest"),
        }
    }

    #[test]
    fn router_handles_control_response() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json =
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"req-1"}}"#;
        let result = router.route(json);
        match result.action {
            RoutingAction::HandleControlResponse(resp) => {
                assert_eq!(resp.request_id, "req-1");
                assert_eq!(resp.subtype, "success");
            }
            _ => panic!("expected HandleControlResponse"),
        }
    }

    #[test]
    fn router_outbound_only_rejects_mutable() {
        let config = IngressRouterConfig {
            outbound_only: true,
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json =
            r#"{"type":"control_request","request_id":"req-1","request":{"subtype":"interrupt"}}"#;
        let result = router.route(json);
        // 在仅出站模式下，仍然返回 HandleControlRequest，
        // 由调用者决定发送错误响应
        assert!(matches!(
            result.action,
            RoutingAction::HandleControlRequest(_)
        ));
    }

    #[test]
    fn router_forward_assistant() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json = r#"{"type":"assistant","uuid":"u2","message":{"content":"response"}}"#;
        let result = router.route(json);
        assert!(matches!(
            result.action,
            RoutingAction::ForwardAssistantMessage(_)
        ));
    }

    #[test]
    fn router_parse_error() {
        let config = IngressRouterConfig::default();
        let mut router = IngressRouter::new(config);
        let result = router.route("not json");
        assert!(matches!(result.action, RoutingAction::ParseError(_)));
    }

    #[test]
    fn router_handles_formatted_control_request_with_tool_input_object() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json = r#"{
            "type": "control_request",
            "requestId": "req-camel",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "bash",
                "tool_use_id": "tu-1",
                "input": {
                    "command": "pwd",
                    "timeout": 1000
                }
            }
        }"#;

        let result = router.route(json);

        match result.action {
            RoutingAction::HandleControlRequest(req) => {
                assert_eq!(req.request_id, "req-camel");
                assert_eq!(req.subtype, SDKControlRequestSubtype::CanUseTool);
                assert_eq!(req.tool_name.as_deref(), Some("bash"));
                assert_eq!(req.tool_use_id.as_deref(), Some("tu-1"));
                assert_eq!(
                    serde_json::from_str::<Value>(req.tool_input.as_deref().unwrap()).unwrap(),
                    serde_json::json!({"command": "pwd", "timeout": 1000})
                );
                assert!(req.description.is_none());
            }
            _ => panic!("expected HandleControlRequest"),
        }
    }

    #[test]
    fn router_preserves_bridge_permission_prompt_fields() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json = r#"{
            "type": "control_request",
            "request_id": "req-perm",
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "bash",
                "tool_use_id": "tu-1",
                "input": {"command": "rm -rf tmp"},
                "description": "Run shell command",
                "permissionSuggestions": [{
                    "type": "addRules",
                    "rules": ["Bash(rm -rf tmp)"],
                    "behavior": "deny",
                    "destination": "userSettings"
                }],
                "blockedPath": "tmp"
            }
        }"#;

        let result = router.route(json);

        match result.action {
            RoutingAction::HandleControlRequest(req) => {
                assert_eq!(req.description.as_deref(), Some("Run shell command"));
                assert_eq!(req.blocked_path.as_deref(), Some("tmp"));
                assert_eq!(
                    serde_json::from_str::<Value>(req.permission_suggestions.as_deref().unwrap())
                        .unwrap()[0]["destination"],
                    "userSettings"
                );
            }
            _ => panic!("expected HandleControlRequest"),
        }
    }

    #[test]
    fn router_handles_nested_control_response_request_id() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let mut router = IngressRouter::new(config);
        let json = r#"{
            "type": "control_response",
            "response": {
                "subtype": "error",
                "requestId": "req-camel",
                "error": "blocked"
            }
        }"#;

        let result = router.route(json);

        match result.action {
            RoutingAction::HandleControlResponse(resp) => {
                assert_eq!(resp.request_id, "req-camel");
                assert_eq!(resp.subtype, "error");
                assert_eq!(resp.error.as_deref(), Some("blocked"));
            }
            _ => panic!("expected HandleControlResponse"),
        }
    }

    #[test]
    fn make_control_response_success() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let router = IngressRouter::new(config);
        let json = router.make_control_response("req-1", true, None);
        assert!(json.contains("control_response"));
        assert!(json.contains("req-1"));
        assert!(json.contains("success"));
    }

    #[test]
    fn make_control_response_error() {
        let config = IngressRouterConfig {
            session_id: "sess-1".to_string(),
            ..Default::default()
        };
        let router = IngressRouter::new(config);
        let json = router.make_control_response("req-1", false, Some("denied"));
        assert!(json.contains("denied"));
    }

    #[test]
    fn extract_title_text_basic() {
        assert_eq!(
            extract_title_text("hello world"),
            Some("hello world".to_string())
        );
        assert_eq!(extract_title_text("   "), None);
        assert_eq!(extract_title_text(""), None);
    }

    #[test]
    fn extract_title_text_strips_tags() {
        assert_eq!(
            extract_title_text("<ide_opened_file>real content"),
            Some("real content".to_string())
        );
    }

    #[test]
    fn extract_title_text_truncates() {
        let long = "a".repeat(100);
        let title = extract_title_text(&long).unwrap();
        assert!(title.len() <= 80);
        assert!(title.ends_with("..."));
    }

    #[test]
    fn is_eligible_bridge_message_check() {
        assert!(is_eligible_bridge_message("user"));
        assert!(is_eligible_bridge_message("assistant"));
        assert!(is_eligible_bridge_message("system"));
        assert!(!is_eligible_bridge_message("tool_result"));
    }

    #[test]
    fn extract_json_string_basic() {
        let json = r#"{"type":"user","uuid":"abc-123"}"#;
        assert_eq!(
            extract_json_string(json, "uuid"),
            Some("abc-123".to_string())
        );
        assert_eq!(extract_json_string(json, "missing"), None);
    }

    #[test]
    fn extract_nested_json_string_basic() {
        let json = r#"{"request":{"subtype":"can_use_tool","tool_name":"bash"}}"#;
        assert_eq!(
            extract_nested_json_string(json, "request", "subtype"),
            Some("can_use_tool".to_string())
        );
        assert_eq!(
            extract_nested_json_string(json, "request", "tool_name"),
            Some("bash".to_string())
        );
    }
}
