//! 远程权限桥接。
//!
//! 处理远程权限请求/响应流程，包括合成助手消息和远程工具描述。

use crate::message_adapter::{SDKControlRequest, SDKControlRequestSubtype};
use serde_json::Value;
use serde_json::json;

/// 权限行为。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionBehavior {
    /// 允许。
    Allow,
    /// 拒绝。
    Deny,
}

/// 权限请求详情。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequestDetail {
    /// 请求 ID。
    pub request_id: String,
    /// 工具名称。
    pub tool_name: String,
    /// 工具使用 ID。
    pub tool_use_id: String,
    /// 工具输入（JSON 字符串）。
    pub tool_input: String,
    /// 权限请求描述。
    pub description: Option<String>,
    /// 权限建议（JSON 字符串）。
    pub permission_suggestions: Option<String>,
    /// 被阻塞路径。
    pub blocked_path: Option<String>,
    /// 权限行为。
    pub behavior: PermissionBehavior,
    /// 拒绝消息（Deny 时使用）。
    pub deny_message: Option<String>,
}

impl PermissionRequestDetail {
    /// 从控制请求创建权限请求详情。
    pub fn from_control_request(req: &SDKControlRequest) -> Option<Self> {
        if req.subtype != SDKControlRequestSubtype::CanUseTool {
            return None;
        }
        if req.request_id.trim().is_empty() {
            return None;
        }
        Some(Self {
            request_id: req.request_id.clone(),
            tool_name: req.tool_name.clone().unwrap_or_default(),
            tool_use_id: req.tool_use_id.clone().unwrap_or_default(),
            tool_input: req.tool_input.clone().unwrap_or_else(|| "{}".to_string()),
            description: req.description.clone(),
            permission_suggestions: req.permission_suggestions.clone(),
            blocked_path: req.blocked_path.clone(),
            behavior: PermissionBehavior::Allow,
            deny_message: None,
        })
    }

    /// 设置为允许。
    pub fn allow(mut self) -> Self {
        self.behavior = PermissionBehavior::Allow;
        self.deny_message = None;
        self
    }

    /// 设置为拒绝。
    pub fn deny(mut self, message: impl Into<String>) -> Self {
        self.behavior = PermissionBehavior::Deny;
        self.deny_message = Some(message.into());
        self
    }

    /// 生成响应 JSON。
    pub fn to_response_json(&self) -> String {
        match self.behavior {
            PermissionBehavior::Allow => json!({
                "type": "control_response",
                "response": {
                    "subtype": "success",
                    "request_id": self.request_id,
                    "response": {
                        "behavior": "allow",
                        "updatedInput": {}
                    }
                }
            })
            .to_string(),
            PermissionBehavior::Deny => {
                let msg = self.deny_message.as_deref().unwrap_or("Permission denied");
                json!({
                    "type": "control_response",
                    "response": {
                        "subtype": "success",
                        "request_id": self.request_id,
                        "response": {
                            "behavior": "deny",
                            "message": msg
                        }
                    }
                })
                .to_string()
            }
        }
    }
}

/// 远程工具描述。
///
/// 当远程 CCR 拥有本地 CLI 不知道的工具（例如 MCP 工具）时使用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteToolDescriptor {
    /// 工具名称。
    pub name: String,
    /// 工具描述。
    pub description: String,
    /// 是否只读。
    pub read_only: bool,
    /// 是否为 MCP 工具。
    pub is_mcp: bool,
    /// 工具来源，例如 `remote`、`mcp` 或具体桥接服务名。
    pub source: String,
}

/// 旧接口兼容别名。
pub type ToolStub = RemoteToolDescriptor;

impl RemoteToolDescriptor {
    /// 创建远程工具描述。
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            description: format!("Remote tool: {}", name),
            name,
            read_only: false,
            is_mcp: false,
            source: "remote".to_string(),
        }
    }

    /// 设置描述。
    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = desc.into();
        self
    }

    /// 设置为只读。
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// 设置为 MCP 工具。
    pub fn mcp(mut self) -> Self {
        self.is_mcp = true;
        self.source = "mcp".to_string();
        self
    }

    /// 设置工具来源。
    pub fn with_source(mut self, source: impl Into<String>) -> Self {
        self.source = source.into();
        self
    }

    /// 渲染工具输入摘要。
    pub fn render_input_summary(&self, input: &str) -> String {
        let trimmed = input.trim();
        if trimmed.is_empty() || trimmed == "{}" {
            return String::new();
        }
        if let Ok(Value::Object(object)) = serde_json::from_str::<Value>(trimmed) {
            let pairs = object
                .iter()
                .take(3)
                .map(|(key, value)| format!("{key}: {}", compact_json_value(value)))
                .collect::<Vec<_>>();
            if pairs.is_empty() {
                String::new()
            } else {
                pairs.join(", ")
            }
        } else {
            trimmed.chars().take(120).collect::<String>()
        }
    }
}

/// 合成助手消息。
///
/// 为远程权限请求创建合成的 AssistantMessage。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntheticAssistantMessage {
    /// 消息 UUID。
    pub uuid: String,
    /// 消息 ID。
    pub message_id: String,
    /// 工具使用 ID。
    pub tool_use_id: String,
    /// 工具名称。
    pub tool_name: String,
    /// 工具输入。
    pub tool_input: String,
    /// 权限请求描述。
    pub description: Option<String>,
    /// 权限建议（JSON 字符串）。
    pub permission_suggestions: Option<String>,
    /// 被阻塞路径。
    pub blocked_path: Option<String>,
    /// 时间戳。
    pub timestamp: String,
}

impl SyntheticAssistantMessage {
    /// 从权限请求创建合成消息。
    pub fn from_permission_request(detail: &PermissionRequestDetail) -> Self {
        Self {
            uuid: format!("remote-{}", detail.request_id),
            message_id: format!("remote-{}", detail.request_id),
            tool_use_id: detail.tool_use_id.clone(),
            tool_name: detail.tool_name.clone(),
            tool_input: detail.tool_input.clone(),
            description: detail.description.clone(),
            permission_suggestions: detail.permission_suggestions.clone(),
            blocked_path: detail.blocked_path.clone(),
            timestamp: chrono_now(),
        }
    }

    /// 序列化为 JSON。
    pub fn to_json(&self) -> String {
        json!({
            "type": "assistant",
            "uuid": self.uuid,
            "message": {
                "id": self.message_id,
                "type": "message",
                "role": "assistant",
                "content": [{
                    "type": "tool_use",
                    "id": self.tool_use_id,
                    "name": self.tool_name,
                    "input": normalized_tool_input_value(&self.tool_input)
                }]
            },
            "remote_permission": {
                "description": self.description,
                "permissionSuggestions": optional_json_value(&self.permission_suggestions),
                "blockedPath": self.blocked_path
            },
            "timestamp": self.timestamp
        })
        .to_string()
    }
}

/// 远程权限桥接器。
///
/// 管理远程权限请求/响应流程。
pub struct RemotePermissionBridge {
    /// 待处理的权限请求。
    pending_requests: Vec<PermissionRequestDetail>,
    /// 远程工具描述缓存。
    tool_descriptors: Vec<RemoteToolDescriptor>,
}

impl RemotePermissionBridge {
    /// 创建权限桥接器。
    pub fn new() -> Self {
        Self {
            pending_requests: Vec::new(),
            tool_descriptors: Vec::new(),
        }
    }

    /// 处理权限请求。
    ///
    /// 返回权限请求详情，供 UI 展示。
    pub fn handle_request(&mut self, req: &SDKControlRequest) -> Option<PermissionRequestDetail> {
        let detail = PermissionRequestDetail::from_control_request(req)?;
        if let Some(existing) = self
            .pending_requests
            .iter_mut()
            .find(|pending| pending.request_id == detail.request_id)
        {
            *existing = detail.clone();
            return Some(detail);
        }
        self.pending_requests.push(detail.clone());
        Some(detail)
    }

    /// 确认权限请求（允许）。
    pub fn allow_request(&mut self, request_id: &str) -> Option<String> {
        if let Some(pos) = self
            .pending_requests
            .iter()
            .position(|r| r.request_id == request_id)
        {
            let mut detail = self.pending_requests.remove(pos);
            detail.behavior = PermissionBehavior::Allow;
            Some(detail.to_response_json())
        } else {
            None
        }
    }

    /// 拒绝权限请求。
    pub fn deny_request(&mut self, request_id: &str, message: &str) -> Option<String> {
        if let Some(pos) = self
            .pending_requests
            .iter()
            .position(|r| r.request_id == request_id)
        {
            let mut detail = self.pending_requests.remove(pos);
            detail.behavior = PermissionBehavior::Deny;
            detail.deny_message = Some(message.to_string());
            Some(detail.to_response_json())
        } else {
            None
        }
    }

    /// 取消权限请求。
    pub fn cancel_request(&mut self, request_id: &str) -> bool {
        if let Some(pos) = self
            .pending_requests
            .iter()
            .position(|r| r.request_id == request_id)
        {
            self.pending_requests.remove(pos);
            true
        } else {
            false
        }
    }

    /// 获取待处理请求列表。
    pub fn pending_requests(&self) -> &[PermissionRequestDetail] {
        &self.pending_requests
    }

    /// 是否有待处理请求。
    pub fn has_pending(&self) -> bool {
        !self.pending_requests.is_empty()
    }

    /// 注册远程工具描述。
    pub fn register_tool_descriptor(&mut self, descriptor: RemoteToolDescriptor) {
        if let Some(existing) = self
            .tool_descriptors
            .iter_mut()
            .find(|tool| tool.name == descriptor.name)
        {
            *existing = descriptor;
        } else {
            self.tool_descriptors.push(descriptor);
        }
    }

    /// 获取远程工具描述。
    pub fn get_tool_descriptor(&self, name: &str) -> Option<&RemoteToolDescriptor> {
        self.tool_descriptors.iter().find(|tool| tool.name == name)
    }

    /// 注册工具存根。
    ///
    /// 该方法保留旧调用名，内部使用远程工具描述。
    pub fn register_tool_stub(&mut self, stub: ToolStub) {
        self.register_tool_descriptor(stub);
    }

    /// 获取工具存根。
    pub fn get_tool_stub(&self, name: &str) -> Option<&ToolStub> {
        self.get_tool_descriptor(name)
    }

    /// 创建合成助手消息。
    pub fn create_synthetic_message(
        &self,
        detail: &PermissionRequestDetail,
    ) -> SyntheticAssistantMessage {
        SyntheticAssistantMessage::from_permission_request(detail)
    }
}

impl Default for RemotePermissionBridge {
    fn default() -> Self {
        Self::new()
    }
}

/// 获取当前时间的 ISO 8601 字符串。
fn chrono_now() -> String {
    let duration = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = duration.as_secs();
    // 转换为年月日时分秒
    let days = secs / 86400;
    let time_of_day = secs % 86400;
    let hours = time_of_day / 3600;
    let minutes = (time_of_day % 3600) / 60;
    let seconds = time_of_day % 60;

    // 从 1970-01-01 开始计算年月日
    let mut year = 1970i64;
    let mut remaining_days = days as i64;
    loop {
        let days_in_year = if is_leap_year(year) { 366 } else { 365 };
        if remaining_days < days_in_year {
            break;
        }
        remaining_days -= days_in_year;
        year += 1;
    }
    let is_leap = is_leap_year(year);
    let days_in_month = [
        31,
        if is_leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0usize;
    for (i, &days) in days_in_month.iter().enumerate() {
        if remaining_days < days {
            month = i;
            break;
        }
        remaining_days -= days;
    }
    let day = remaining_days + 1;

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year,
        month + 1,
        day,
        hours,
        minutes,
        seconds
    )
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// 渲染紧凑 JSON 值，用于权限弹窗中的输入摘要。
fn compact_json_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(boolean) => boolean.to_string(),
        Value::Null => "null".to_string(),
        Value::Array(values) => format!("[{} items]", values.len()),
        Value::Object(object) => format!("{{{} keys}}", object.len()),
    }
}

/// 规范化远程工具输入。
///
/// 旧远端可能直接传入 JSON 字符串，也可能传入普通文本。合成 assistant 消息必须保持
/// 合法 JSON：合法 JSON 原样作为 input，普通文本则封装为字符串值。
fn normalized_tool_input_value(input: &str) -> Value {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        Value::Object(Default::default())
    } else {
        serde_json::from_str::<Value>(trimmed).unwrap_or_else(|_| Value::String(input.to_string()))
    }
}

fn optional_json_value(input: &Option<String>) -> Option<Value> {
    input.as_deref().map(|value| {
        serde_json::from_str::<Value>(value).unwrap_or_else(|_| Value::String(value.to_string()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message_adapter::SDKControlRequestSubtype;

    #[test]
    fn permission_request_from_control_request() {
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        let detail = PermissionRequestDetail::from_control_request(&req).unwrap();
        assert_eq!(detail.request_id, "req-1");
        assert_eq!(detail.tool_name, "bash");
        assert_eq!(detail.tool_use_id, "tool-1");
    }

    #[test]
    fn permission_request_preserves_bridge_permission_prompt_fields() {
        let mut req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        req.tool_input = Some(r#"{"command":"rm -rf tmp"}"#.to_string());
        req.description = Some("Run shell command".to_string());
        req.permission_suggestions = Some(
            serde_json::json!([{
                "type": "addRules",
                "rules": ["Bash(rm -rf tmp)"],
                "behavior": "deny",
                "destination": "userSettings"
            }])
            .to_string(),
        );
        req.blocked_path = Some("tmp".to_string());

        let detail = PermissionRequestDetail::from_control_request(&req).unwrap();

        assert_eq!(detail.description.as_deref(), Some("Run shell command"));
        assert_eq!(detail.blocked_path.as_deref(), Some("tmp"));
        assert_eq!(
            serde_json::from_str::<Value>(detail.permission_suggestions.as_deref().unwrap())
                .unwrap()[0]["type"],
            "addRules"
        );

        let synthetic = SyntheticAssistantMessage::from_permission_request(&detail);
        let value: Value = serde_json::from_str(&synthetic.to_json()).unwrap();
        assert_eq!(
            value["remote_permission"]["description"],
            "Run shell command"
        );
        assert_eq!(value["remote_permission"]["blockedPath"], "tmp");
        assert_eq!(
            value["remote_permission"]["permissionSuggestions"][0]["behavior"],
            "deny"
        );
    }

    #[test]
    fn permission_request_from_non_tool_request() {
        let req = SDKControlRequest::new("req-1", SDKControlRequestSubtype::Initialize);
        assert!(PermissionRequestDetail::from_control_request(&req).is_none());
    }

    #[test]
    fn permission_request_allow_deny() {
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        let detail = PermissionRequestDetail::from_control_request(&req).unwrap();

        let allowed = detail.clone().allow();
        assert_eq!(allowed.behavior, PermissionBehavior::Allow);
        assert!(allowed.deny_message.is_none());

        let denied = detail.deny("not allowed");
        assert_eq!(denied.behavior, PermissionBehavior::Deny);
        assert_eq!(denied.deny_message, Some("not allowed".to_string()));
    }

    #[test]
    fn permission_request_response_json() {
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        let detail = PermissionRequestDetail::from_control_request(&req).unwrap();

        let allow_json = detail.clone().allow().to_response_json();
        let allow_value: Value = serde_json::from_str(&allow_json).unwrap();
        assert_eq!(allow_value["type"], "control_response");
        assert_eq!(allow_value["response"]["request_id"], "req-1");
        assert_eq!(allow_value["response"]["response"]["behavior"], "allow");
        assert_eq!(
            allow_value["response"]["response"]["updatedInput"],
            json!({})
        );
        assert!(allow_value["response"]["response"]["updated_input"].is_null());

        let deny_json = detail.deny("blocked \"quoted\"").to_response_json();
        let deny_value: Value = serde_json::from_str(&deny_json).unwrap();
        assert_eq!(deny_value["response"]["response"]["behavior"], "deny");
        assert_eq!(
            deny_value["response"]["response"]["message"],
            "blocked \"quoted\""
        );
    }

    #[test]
    fn permission_request_rejects_empty_request_id() {
        let req = SDKControlRequest::can_use_tool("", "bash", "tool-1");
        assert!(PermissionRequestDetail::from_control_request(&req).is_none());
    }

    #[test]
    fn tool_stub_basic() {
        let stub = ToolStub::new("my_tool");
        assert_eq!(stub.name, "my_tool");
        assert!(!stub.read_only);
        assert!(!stub.is_mcp);
        assert_eq!(stub.source, "remote");
    }

    #[test]
    fn tool_stub_with_options() {
        let stub = ToolStub::new("mcp_tool")
            .with_description("An MCP tool")
            .read_only()
            .mcp();
        assert!(stub.read_only);
        assert!(stub.is_mcp);
        assert_eq!(stub.source, "mcp");
        assert_eq!(stub.description, "An MCP tool");
    }

    #[test]
    fn tool_stub_render_input() {
        let stub = ToolStub::new("bash");
        let summary =
            stub.render_input_summary(r#"{"command":"ls -la","timeout":1000,"env":{"A":"B"}}"#);
        let mut fields: Vec<_> = summary.split(", ").collect();
        fields.sort_unstable();
        assert_eq!(
            fields,
            ["command: ls -la", "env: {1 keys}", "timeout: 1000"]
        );
    }

    #[test]
    fn tool_descriptor_render_input_falls_back_to_trimmed_text() {
        let descriptor = RemoteToolDescriptor::new("custom").with_source("bridge");
        let summary = descriptor.render_input_summary("plain text input");
        assert_eq!(summary, "plain text input");
        assert_eq!(descriptor.source, "bridge");
    }

    #[test]
    fn tool_descriptor_render_input_empty_matches_ts_stub() {
        let descriptor = RemoteToolDescriptor::new("custom");

        assert_eq!(descriptor.render_input_summary("{}"), "");
        assert_eq!(descriptor.render_input_summary("   "), "");
    }

    #[test]
    fn synthetic_assistant_message() {
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        let detail = PermissionRequestDetail::from_control_request(&req).unwrap();
        let msg = SyntheticAssistantMessage::from_permission_request(&detail);
        assert_eq!(msg.tool_name, "bash");
        assert_eq!(msg.tool_use_id, "tool-1");
        let json = msg.to_json();
        let value: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["type"], "assistant");
        assert_eq!(value["message"]["content"][0]["type"], "tool_use");
        assert_eq!(value["message"]["content"][0]["input"], json!({}));
    }

    #[test]
    fn synthetic_assistant_message_normalizes_invalid_tool_input() {
        let mut req = SDKControlRequest::can_use_tool("req-1", "custom", "tool-1");
        req.tool_input = Some("plain text that is not json".to_string());
        let detail = PermissionRequestDetail::from_control_request(&req).unwrap();
        let msg = SyntheticAssistantMessage::from_permission_request(&detail);
        let value: Value = serde_json::from_str(&msg.to_json()).unwrap();
        assert_eq!(
            value["message"]["content"][0]["input"],
            Value::String("plain text that is not json".to_string())
        );
    }

    #[test]
    fn synthetic_assistant_message_preserves_json_tool_input() {
        let mut req = SDKControlRequest::can_use_tool("req-1", "custom", "tool-1");
        req.tool_input = Some(r#"{"command":"pwd","timeout":1000}"#.to_string());
        let detail = PermissionRequestDetail::from_control_request(&req).unwrap();
        let msg = SyntheticAssistantMessage::from_permission_request(&detail);
        let value: Value = serde_json::from_str(&msg.to_json()).unwrap();
        assert_eq!(
            value["message"]["content"][0]["input"],
            json!({"command":"pwd","timeout":1000})
        );
    }

    #[test]
    fn permission_bridge_handle_and_allow() {
        let mut bridge = RemotePermissionBridge::new();
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        let detail = bridge.handle_request(&req).unwrap();
        assert_eq!(detail.request_id, "req-1");
        assert!(bridge.has_pending());

        let response = bridge.allow_request("req-1").unwrap();
        assert!(response.contains("allow"));
        assert!(!bridge.has_pending());
    }

    #[test]
    fn permission_bridge_replaces_duplicate_request_id() {
        let mut bridge = RemotePermissionBridge::new();
        let first = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        let mut second = SDKControlRequest::can_use_tool("req-1", "read", "tool-2");
        second.tool_input = Some(r#"{"file_path":"README.md"}"#.to_string());

        bridge.handle_request(&first).unwrap();
        bridge.handle_request(&second).unwrap();

        assert_eq!(bridge.pending_requests().len(), 1);
        assert_eq!(bridge.pending_requests()[0].tool_name, "read");
        assert_eq!(bridge.pending_requests()[0].tool_use_id, "tool-2");
    }

    #[test]
    fn permission_bridge_handle_and_deny() {
        let mut bridge = RemotePermissionBridge::new();
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        bridge.handle_request(&req);

        let response = bridge.deny_request("req-1", "not allowed").unwrap();
        assert!(response.contains("deny"));
        assert!(response.contains("not allowed"));
    }

    #[test]
    fn permission_bridge_cancel() {
        let mut bridge = RemotePermissionBridge::new();
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        bridge.handle_request(&req);
        assert!(bridge.has_pending());

        assert!(bridge.cancel_request("req-1"));
        assert!(!bridge.has_pending());
    }

    #[test]
    fn permission_bridge_cancel_nonexistent() {
        let mut bridge = RemotePermissionBridge::new();
        assert!(!bridge.cancel_request("nonexistent"));
    }

    #[test]
    fn permission_bridge_tool_stubs() {
        let mut bridge = RemotePermissionBridge::new();
        bridge.register_tool_stub(ToolStub::new("mcp_tool").mcp());
        let stub = bridge.get_tool_stub("mcp_tool").unwrap();
        assert!(stub.is_mcp);
        assert!(bridge.get_tool_stub("unknown").is_none());
    }

    #[test]
    fn permission_bridge_tool_descriptor_replaces_by_name() {
        let mut bridge = RemotePermissionBridge::new();
        bridge.register_tool_descriptor(RemoteToolDescriptor::new("tool").with_description("old"));
        bridge.register_tool_descriptor(
            RemoteToolDescriptor::new("tool")
                .with_description("new")
                .read_only(),
        );
        let descriptor = bridge.get_tool_descriptor("tool").unwrap();
        assert_eq!(descriptor.description, "new");
        assert!(descriptor.read_only);
    }

    #[test]
    fn permission_bridge_create_synthetic() {
        let mut bridge = RemotePermissionBridge::new();
        let req = SDKControlRequest::can_use_tool("req-1", "bash", "tool-1");
        let detail = bridge.handle_request(&req).unwrap();
        let msg = bridge.create_synthetic_message(&detail);
        assert_eq!(msg.tool_name, "bash");
    }
}
