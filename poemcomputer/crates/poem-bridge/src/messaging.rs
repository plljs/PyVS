//! 桥接消息层。
//!
//! 处理 WebSocket 消息解析、路由和去重。

use crate::types::{ControlRequest, ControlResponse, SdkMessage};
use poem_protocol::Message;
use std::collections::VecDeque;
use std::sync::Arc;

/// 用于去重的有界 UUID 集合。
///
/// 使用环形缓冲区跟踪最近的 UUID 并防止重复。
#[derive(Debug)]
pub struct BoundedUuidSet {
    /// UUID 环形缓冲区。
    uuids: VecDeque<String>,
    /// 最大容量。
    capacity: usize,
}

impl BoundedUuidSet {
    /// 创建新的有界 UUID 集合。
    pub fn new(capacity: usize) -> Self {
        Self {
            uuids: VecDeque::with_capacity(capacity),
            capacity,
        }
    }

    /// 将 UUID 添加到集合。
    pub fn add(&mut self, uuid: impl Into<String>) {
        let uuid = uuid.into();
        if self.uuids.len() >= self.capacity {
            self.uuids.pop_front();
        }
        self.uuids.push_back(uuid);
    }

    /// 检查集合中是否包含 UUID。
    pub fn contains(&self, uuid: &str) -> bool {
        self.uuids.iter().any(|u| u == uuid)
    }

    /// 清除所有 UUID。
    pub fn clear(&mut self) {
        self.uuids.clear();
    }

    /// 获取 UUID 数量。
    pub fn len(&self) -> usize {
        self.uuids.len()
    }

    /// 检查是否为空。
    pub fn is_empty(&self) -> bool {
        self.uuids.is_empty()
    }
}

impl Default for BoundedUuidSet {
    fn default() -> Self {
        Self::new(1000)
    }
}

/// 检查值是否为 SDK 消息。
pub fn is_sdk_message(value: &serde_json::Value) -> bool {
    value.get("type").is_some()
}

/// 检查消息是否符合桥接转发条件。
pub fn is_el_bridge_message(message: &Message) -> bool {
    match message.role {
        poem_protocol::MessageRole::User => true,
        poem_protocol::MessageRole::Assistant => true,
        poem_protocol::MessageRole::System => false, // System messages are internal
    }
}

/// 处理来自 WebSocket 的入口消息。
pub fn handle_ingress_message(
    json: &str,
    recent_uuids: &mut BoundedUuidSet,
) -> Result<Option<SdkMessage>, serde_json::Error> {
    let value: serde_json::Value = serde_json::from_str(json)?;

    // 规范化控制消息键（从 camelCase 转为 snake_case）
    let value = normalize_control_message_keys(&value);

    // 检查是否为 SDK 消息
    if !is_sdk_message(&value) {
        return Ok(None);
    }

    // 按 SDK 消息解析
    let message: SdkMessage = serde_json::from_value(value)?;

    // 检查回显（重复 UUID）
    if let SdkMessage::User { uuid, .. } | SdkMessage::Assistant { uuid, .. } = &message {
        if recent_uuids.contains(uuid) {
            tracing::debug!("Ignoring echo message: {}", uuid);
            return Ok(None);
        }
        recent_uuids.add(uuid.clone());
    }

    Ok(Some(message))
}

/// 将控制平面变更应用到实时会话运行时后的结果。
///
/// `Ok(())` 表示变更已实际应用；`Err(reason)` 包含桥接层转发给服务器的
/// 人类可读失败原因。
pub type ControlApplyResult = Result<(), String>;

/// 将服务器控制请求应用到实时会话运行时。
///
/// 每个变更请求（`SetModel`、`SetMaxThinkingTokens`、`SetPermissionMode`、`Interrupt`）
/// 都委托给注入的回调，由回调执行实际变更并报告真实结果。未为某项变更连接回调时，
/// 处理器会报告 `success: false`（权限模式采用拒绝策略），而不是伪造成功——桥接层
/// 绝不能在没有发生任何变化时告诉服务器变更已应用。
///
/// `Initialize` 无需回调；它只公布静态能力。
#[allow(clippy::type_complexity)]
pub struct ControlRequestHandler<'a> {
    /// 应用模型变更；接收请求的模型 ID。
    set_model: Option<Box<dyn FnMut(&str) -> ControlApplyResult + Send + 'a>>,
    /// 应用最大思考令牌数变更。
    set_max_thinking_tokens: Option<Box<dyn FnMut(u32) -> ControlApplyResult + Send + 'a>>,
    /// 应用权限模式变更。
    set_permission_mode: Option<Box<dyn FnMut(&str) -> ControlApplyResult + Send + 'a>>,
    /// 应用中断；接收可选原因。
    interrupt: Option<Box<dyn FnMut(Option<&str>) -> ControlApplyResult + Send + 'a>>,
}

impl<'a> Default for ControlRequestHandler<'a> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a> ControlRequestHandler<'a> {
    /// 创建未连接任何回调的处理器。
    ///
    /// 在此状态下每项变更都报告为“未应用”（`success:
    /// false`），而不是伪造成功。
    pub fn new() -> Self {
        Self {
            set_model: None,
            set_max_thinking_tokens: None,
            set_permission_mode: None,
            interrupt: None,
        }
    }

    /// 连接将模型变更应用到实时运行时的回调。
    pub fn on_set_model(mut self, cb: impl FnMut(&str) -> ControlApplyResult + Send + 'a) -> Self {
        self.set_model = Some(Box::new(cb));
        self
    }

    /// 连接应用最大思考令牌数变更的回调。
    pub fn on_set_max_thinking_tokens(
        mut self,
        cb: impl FnMut(u32) -> ControlApplyResult + Send + 'a,
    ) -> Self {
        self.set_max_thinking_tokens = Some(Box::new(cb));
        self
    }

    /// 连接应用权限模式变更的回调。
    pub fn on_set_permission_mode(
        mut self,
        cb: impl FnMut(&str) -> ControlApplyResult + Send + 'a,
    ) -> Self {
        self.set_permission_mode = Some(Box::new(cb));
        self
    }

    /// 连接执行中断的回调。
    pub fn on_interrupt(
        mut self,
        cb: impl FnMut(Option<&str>) -> ControlApplyResult + Send + 'a,
    ) -> Self {
        self.interrupt = Some(Box::new(cb));
        self
    }

    /// 处理控制请求，通过已连接的回调应用实际变更并报告真实结果。
    pub fn handle(&mut self, request: ControlRequest) -> ControlResponse {
        match request {
            ControlRequest::Initialize { request_id } => ControlResponse::Initialize {
                request_id,
                capabilities: vec![
                    "streaming".to_string(),
                    "tools".to_string(),
                    "permissions".to_string(),
                ],
            },
            ControlRequest::SetModel { request_id, model } => {
                let success = match self.set_model.as_mut() {
                    Some(cb) => match cb(&model) {
                        Ok(()) => true,
                        Err(reason) => {
                            tracing::warn!(model = %model, reason = %reason, "SetModel apply failed");
                            false
                        }
                    },
                    None => {
                        tracing::warn!(
                            model = %model,
                            "SetModel requested but no model-setter callback is wired; reporting not-applied"
                        );
                        false
                    }
                };
                ControlResponse::SetModel {
                    request_id,
                    success,
                }
            }
            ControlRequest::SetMaxThinkingTokens {
                request_id,
                max_thinking_tokens,
            } => {
                let success = match self.set_max_thinking_tokens.as_mut() {
                    Some(cb) => cb(max_thinking_tokens)
                        .map_err(|reason| {
                            tracing::warn!(reason = %reason, "SetMaxThinkingTokens apply failed");
                        })
                        .is_ok(),
                    None => false,
                };
                ControlResponse::SetMaxThinkingTokens {
                    request_id,
                    success,
                }
            }
            ControlRequest::SetPermissionMode {
                request_id,
                permission_mode,
            } => {
                let (success, policy) = match self.set_permission_mode.as_mut() {
                    Some(cb) => match cb(&permission_mode) {
                        Ok(()) => (
                            true,
                            crate::types::PermissionPolicy {
                                allow: true,
                                reason: None,
                            },
                        ),
                        Err(reason) => (
                            false,
                            crate::types::PermissionPolicy {
                                allow: false,
                                reason: Some(reason),
                            },
                        ),
                    },
                    None => (
                        false,
                        crate::types::PermissionPolicy {
                            allow: false,
                            reason: Some(
                                "no permission-mode callback wired; change not applied".to_string(),
                            ),
                        },
                    ),
                };
                ControlResponse::SetPermissionMode {
                    request_id,
                    success,
                    policy,
                }
            }
            ControlRequest::Interrupt { request_id, reason } => {
                let success = match self.interrupt.as_mut() {
                    Some(cb) => cb(reason.as_deref())
                        .map_err(|e| {
                            tracing::warn!(reason = %e, "Interrupt apply failed");
                        })
                        .is_ok(),
                    None => false,
                };
                ControlResponse::Interrupt {
                    request_id,
                    success,
                }
            }
        }
    }
}

/// 处理服务器控制请求。
///
/// [`ControlRequestHandler`] 的向后兼容便捷包装器，
/// 未连接任何回调：`Initialize` 仍返回能力，但每项
/// 变更都报告为“未应用”（`success: false`），而不是伪造
/// 成功。能够实际变更实时运行时的调用方应构建
/// 请改用带有适当 `on_*` 回调的 [`ControlRequestHandler`]，并调用
/// [`ControlRequestHandler::handle`]。
pub fn handle_server_control_request(request: ControlRequest) -> ControlResponse {
    ControlRequestHandler::new().handle(request)
}

/// 将控制消息键从 camelCase 规范化为 snake_case。
fn normalize_control_message_keys(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut new_map = serde_json::Map::new();
            for (key, val) in map {
                let new_key = camel_to_snake(key);
                new_map.insert(new_key, normalize_control_message_keys(val));
            }
            serde_json::Value::Object(new_map)
        }
        serde_json::Value::Array(arr) => {
            serde_json::Value::Array(arr.iter().map(normalize_control_message_keys).collect())
        }
        _ => value.clone(),
    }
}

/// 将 camelCase 转换为 snake_case。
fn camel_to_snake(s: &str) -> String {
    let mut result = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                result.push('_');
            }
            result.push(c.to_lowercase().next().unwrap_or(c));
        } else {
            result.push(c);
        }
    }
    result
}

/// 从用户消息中提取标题文本。
pub fn extract_title_text(message: &SdkMessage) -> Option<String> {
    match message {
        SdkMessage::User { content, .. } => {
            // 取第一行，截断为最多 100 个字符
            let first_line = content.lines().next().unwrap_or(content);
            Some(first_line.chars().take(100).collect())
        }
        _ => None,
    }
}

/// 消息处理器回调类型。
pub type OnPermissionResponse = Arc<dyn Fn(ControlResponse) + Send + Sync>;
pub type OnControlRequest = Arc<dyn Fn(ControlRequest) -> ControlResponse + Send + Sync>;
pub type OnInboundMessage = Arc<dyn Fn(SdkMessage) + Send + Sync>;
pub type OnSetModel = Arc<dyn Fn(String) + Send + Sync>;
pub type OnSetMaxThinkingTokens = Arc<dyn Fn(u32) + Send + Sync>;
pub type OnSetPermissionMode = Arc<dyn Fn(String) -> crate::types::PermissionPolicy + Send + Sync>;
pub type OnInterrupt = Arc<dyn Fn() + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bounded_uuid_set() {
        let mut set = BoundedUuidSet::new(3);

        set.add("uuid1");
        set.add("uuid2");
        set.add("uuid3");

        assert!(set.contains("uuid1"));
        assert!(set.contains("uuid2"));
        assert!(set.contains("uuid3"));

        // 添加第四项时应淘汰第一项
        set.add("uuid4");
        assert!(!set.contains("uuid1"));
        assert!(set.contains("uuid4"));
    }

    #[test]
    fn test_camel_to_snake() {
        assert_eq!(camel_to_snake("requestId"), "request_id");
        assert_eq!(camel_to_snake("sessionId"), "session_id");
        assert_eq!(camel_to_snake("maxThinkingTokens"), "max_thinking_tokens");
    }

    #[test]
    fn test_handle_control_request() {
        let request = ControlRequest::Initialize {
            request_id: "req-123".to_string(),
        };
        let response = handle_server_control_request(request);

        match response {
            ControlResponse::Initialize {
                request_id,
                capabilities,
            } => {
                assert_eq!(request_id, "req-123");
                assert!(capabilities.contains(&"streaming".to_string()));
            }
            _ => panic!("Wrong response type"),
        }
    }

    #[test]
    fn test_set_model_without_callback_reports_not_applied() {
        // 无回调时不得伪造 success；必须报告 success: false。
        let response = handle_server_control_request(ControlRequest::SetModel {
            request_id: "r1".to_string(),
            model: "claude-opus-5".to_string(),
        });
        match response {
            ControlResponse::SetModel {
                request_id,
                success,
            } => {
                assert_eq!(request_id, "r1");
                assert!(!success, "无回调的 SetModel 必须报告未应用");
            }
            _ => panic!("Wrong response type"),
        }
    }

    #[test]
    fn test_set_model_with_callback_applies_and_receives_model() {
        use std::sync::{Arc, Mutex};
        let seen = Arc::new(Mutex::new(String::new()));
        let seen_cb = Arc::clone(&seen);
        let mut handler = ControlRequestHandler::new().on_set_model(move |model| {
            *seen_cb.lock().unwrap() = model.to_string();
            Ok(())
        });

        let response = handler.handle(ControlRequest::SetModel {
            request_id: "r2".to_string(),
            model: "claude-sonnet-5".to_string(),
        });
        match response {
            ControlResponse::SetModel { success, .. } => assert!(success),
            _ => panic!("Wrong response type"),
        }
        assert_eq!(*seen.lock().unwrap(), "claude-sonnet-5");
    }

    #[test]
    fn test_set_model_callback_failure_reports_false() {
        let mut handler = ControlRequestHandler::new()
            .on_set_model(|_| Err("provider not available".to_string()));
        let response = handler.handle(ControlRequest::SetModel {
            request_id: "r3".to_string(),
            model: "bogus".to_string(),
        });
        match response {
            ControlResponse::SetModel { success, .. } => {
                assert!(!success, "回调失败必须报告 success: false");
            }
            _ => panic!("Wrong response type"),
        }
    }

    #[test]
    fn test_set_permission_mode_without_callback_denies() {
        let response = handle_server_control_request(ControlRequest::SetPermissionMode {
            request_id: "r4".to_string(),
            permission_mode: "acceptEdits".to_string(),
        });
        match response {
            ControlResponse::SetPermissionMode {
                success, policy, ..
            } => {
                assert!(!success);
                assert!(!policy.allow, "无回调时策略应为拒绝，而非默认放行");
                assert!(policy.reason.is_some());
            }
            _ => panic!("Wrong response type"),
        }
    }

    #[test]
    fn test_interrupt_with_callback_receives_reason() {
        use std::sync::{Arc, Mutex};
        let got: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let got_cb = Arc::clone(&got);
        let mut handler = ControlRequestHandler::new().on_interrupt(move |reason| {
            *got_cb.lock().unwrap() = reason.map(|s| s.to_string());
            Ok(())
        });
        let response = handler.handle(ControlRequest::Interrupt {
            request_id: "r5".to_string(),
            reason: Some("user stop".to_string()),
        });
        match response {
            ControlResponse::Interrupt { success, .. } => assert!(success),
            _ => panic!("Wrong response type"),
        }
        assert_eq!(got.lock().unwrap().as_deref(), Some("user stop"));
    }
}
