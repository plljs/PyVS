//! Bridge 模块。
//!
//! 实现远程 bridge 的消息发送、状态同步和传输集成。

use crate::message_adapter::SDKControlResponse;
use crate::transport::{TransportFrame, WebSocketLikeTransport};
use crate::{RemoteError, RemotePermission};
use poem_i18n::t_with_params;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Bridge 消息。
///
/// 消息包含通道和负载文本，作为 websocket 帧的协议边界。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BridgeMessage {
    /// 通道名称。
    pub channel: String,
    /// 负载文本。
    pub payload: String,
}

impl BridgeMessage {
    /// 创建 bridge 消息。
    pub fn new(channel: impl Into<String>, payload: impl Into<String>) -> Self {
        Self {
            channel: channel.into(),
            payload: payload.into(),
        }
    }

    /// 创建用户消息。
    pub fn user_message(payload: impl Into<String>) -> Self {
        Self::new("user", payload)
    }

    /// 创建助手消息。
    pub fn assistant_message(payload: impl Into<String>) -> Self {
        Self::new("assistant", payload)
    }

    /// 创建系统消息。
    pub fn system_message(payload: impl Into<String>) -> Self {
        Self::new("system", payload)
    }

    /// 创建控制响应消息。
    pub fn control_response(response: &SDKControlResponse) -> Self {
        Self::new("control", response.to_json())
    }
}

/// Bridge 状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeState {
    /// 空闲。
    Idle,
    /// 已连接会话。
    Attached,
    /// 正在重连。
    Reconnecting,
    /// 失败。
    Failed,
}

/// 远程 Bridge。
///
/// Bridge 保存出站消息队列，管理传输和消息路由。
#[derive(Debug, Clone)]
pub struct RemoteBridge {
    /// 消息队列。
    pub messages: Vec<BridgeMessage>,
    /// Bridge 状态。
    pub state: BridgeState,
    /// 会话 ID。
    pub session_id: Option<String>,
    /// 已发送消息的 UUID 集合。
    posted_uuids: VecDeque<String>,
    /// UUID 集合容量。
    uuid_limit: usize,
}

impl Default for RemoteBridge {
    fn default() -> Self {
        Self {
            messages: Vec::new(),
            state: BridgeState::Idle,
            session_id: None,
            posted_uuids: VecDeque::new(),
            uuid_limit: 1000,
        }
    }
}

impl RemoteBridge {
    /// 创建 bridge。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置会话 ID。
    pub fn with_session_id(mut self, id: impl Into<String>) -> Self {
        self.session_id = Some(id.into());
        self
    }

    /// 设置 UUID 容量。
    pub fn with_uuid_limit(mut self, limit: usize) -> Self {
        self.uuid_limit = limit;
        self
    }

    /// 获取当前状态。
    pub fn state(&self) -> BridgeState {
        self.state
    }

    /// 设置状态。
    pub fn set_state(&mut self, state: BridgeState) {
        self.state = state;
    }

    /// 附加到会话。
    pub fn attach(&mut self, session_id: impl Into<String>) {
        self.session_id = Some(session_id.into());
        self.state = BridgeState::Attached;
    }

    /// 断开。
    pub fn detach(&mut self) {
        self.state = BridgeState::Idle;
    }

    /// 记录已发送消息的 UUID。
    pub fn record_posted_uuid(&mut self, uuid: impl Into<String>) {
        let uuid = uuid.into();
        if self.posted_uuids.len() >= self.uuid_limit {
            self.posted_uuids.pop_front();
        }
        self.posted_uuids.push_back(uuid);
    }

    /// 检查 UUID 是否为回声。
    pub fn is_echo(&self, uuid: &str) -> bool {
        self.posted_uuids.iter().any(|u| u == uuid)
    }

    /// 发送 bridge 消息。
    ///
    /// `message` 是消息；`permission` 是远程权限；`cancelled` 和 `timeout` 控制边界。
    pub fn send(
        &mut self,
        message: BridgeMessage,
        permission: RemotePermission,
        cancelled: bool,
        timeout: Duration,
    ) -> Result<(), RemoteError> {
        if cancelled {
            return Err(RemoteError::Cancelled);
        }
        let started_at = Instant::now();
        permission.require_allowed()?;
        if message.channel.trim().is_empty() {
            return Err(RemoteError::InvalidInput {
                reason: t_with_params("remote.bridgeChannelCannotBeEmpty", &[]),
            });
        }
        if started_at.elapsed() > timeout {
            return Err(RemoteError::TimedOut);
        }

        // 记录消息 UUID（如果有）
        if let Some(uuid) = extract_uuid_from_payload(&message.payload) {
            self.record_posted_uuid(uuid);
        }

        self.messages.push(message);
        Ok(())
    }

    /// 通过 websocket-like 传输发送 bridge 消息。
    ///
    /// `transport` 是可注入传输；`message` 是消息；`permission` 控制安全边界。
    pub fn send_with_transport(
        &mut self,
        transport: &mut WebSocketLikeTransport,
        message: BridgeMessage,
        permission: RemotePermission,
        cancelled: bool,
        timeout: Duration,
        redact: bool,
    ) -> Result<(), RemoteError> {
        self.send(message.clone(), permission, cancelled, timeout)?;
        let frame = TransportFrame::new(message.channel, message.payload, redact)?;
        transport.send(frame, cancelled, timeout)
    }

    /// 批量发送消息。
    pub fn send_batch(
        &mut self,
        transport: &mut WebSocketLikeTransport,
        messages: Vec<BridgeMessage>,
        permission: RemotePermission,
        cancelled: bool,
        timeout: Duration,
        redact: bool,
    ) -> Result<(), RemoteError> {
        for msg in messages {
            self.send_with_transport(transport, msg, permission, cancelled, timeout, redact)?;
        }
        Ok(())
    }

    /// 从传输接收消息。
    pub fn receive_from_transport(
        &mut self,
        transport: &mut WebSocketLikeTransport,
    ) -> Result<TransportFrame, RemoteError> {
        transport.receive()
    }

    /// 获取队列中的消息数量。
    pub fn pending_count(&self) -> usize {
        self.messages.len()
    }

    /// 清空消息队列。
    pub fn clear(&mut self) {
        self.messages.clear();
    }

    /// 取出所有消息。
    pub fn take_messages(&mut self) -> Vec<BridgeMessage> {
        std::mem::take(&mut self.messages)
    }
}

/// 从消息负载中提取 UUID。
fn extract_uuid_from_payload(payload: &str) -> Option<String> {
    let pattern = "\"uuid\":\"";
    let start = payload.find(pattern)? + pattern.len();
    let end = payload[start..].find('"')? + start;
    Some(payload[start..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RemotePermissionMode;

    #[test]
    fn bridge_message_new() {
        let msg = BridgeMessage::new("session", "{}");
        assert_eq!(msg.channel, "session");
        assert_eq!(msg.payload, "{}");
    }

    #[test]
    fn bridge_message_helpers() {
        let user = BridgeMessage::user_message("hello");
        assert_eq!(user.channel, "user");

        let assistant = BridgeMessage::assistant_message("response");
        assert_eq!(assistant.channel, "assistant");

        let system = BridgeMessage::system_message("info");
        assert_eq!(system.channel, "system");
    }

    #[test]
    fn bridge_default_state() {
        let bridge = RemoteBridge::new();
        assert_eq!(bridge.state(), BridgeState::Idle);
        assert!(bridge.session_id.is_none());
    }

    #[test]
    fn bridge_attach_detach() {
        let mut bridge = RemoteBridge::new();
        bridge.attach("sess-1");
        assert_eq!(bridge.state(), BridgeState::Attached);
        assert_eq!(bridge.session_id, Some("sess-1".to_string()));
        bridge.detach();
        assert_eq!(bridge.state(), BridgeState::Idle);
    }

    #[test]
    fn bridge_send_checks_permission() {
        let mut bridge = RemoteBridge::new();
        bridge
            .send(
                BridgeMessage::new("session", "{}"),
                RemotePermission {
                    mode: RemotePermissionMode::Allow,
                },
                false,
                Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(bridge.messages.len(), 1);
        assert!(matches!(
            bridge.send(
                BridgeMessage::new("session", "{}"),
                RemotePermission {
                    mode: RemotePermissionMode::Deny,
                },
                false,
                Duration::from_secs(1),
            ),
            Err(RemoteError::PermissionDenied)
        ));
    }

    #[test]
    fn bridge_send_cancelled() {
        let mut bridge = RemoteBridge::new();
        assert!(matches!(
            bridge.send(
                BridgeMessage::new("session", "{}"),
                RemotePermission {
                    mode: RemotePermissionMode::Allow,
                },
                true,
                Duration::from_secs(1),
            ),
            Err(RemoteError::Cancelled)
        ));
    }

    #[test]
    fn bridge_send_empty_channel() {
        let mut bridge = RemoteBridge::new();
        assert!(matches!(
            bridge.send(
                BridgeMessage::new("", "{}"),
                RemotePermission {
                    mode: RemotePermissionMode::Allow,
                },
                false,
                Duration::from_secs(1),
            ),
            Err(RemoteError::InvalidInput { .. })
        ));
    }

    #[test]
    fn bridge_sends_transport_frame() {
        let mut bridge = RemoteBridge::new();
        let mut transport = WebSocketLikeTransport::default();
        transport.open();
        bridge
            .send_with_transport(
                &mut transport,
                BridgeMessage::new("session", "token=abc hello"),
                RemotePermission {
                    mode: RemotePermissionMode::Allow,
                },
                false,
                Duration::from_secs(1),
                true,
            )
            .unwrap();
        let frame = transport.receive().unwrap();
        assert_eq!(frame.payload, "token=<redacted> hello");
    }

    #[test]
    fn bridge_send_batch() {
        let mut bridge = RemoteBridge::new();
        let mut transport = WebSocketLikeTransport::default();
        transport.open();
        let messages = vec![BridgeMessage::new("ch", "a"), BridgeMessage::new("ch", "b")];
        bridge
            .send_batch(
                &mut transport,
                messages,
                RemotePermission {
                    mode: RemotePermissionMode::Allow,
                },
                false,
                Duration::from_secs(1),
                false,
            )
            .unwrap();
        assert_eq!(transport.receive().unwrap().payload, "a");
        assert_eq!(transport.receive().unwrap().payload, "b");
    }

    #[test]
    fn bridge_echo_detection() {
        let mut bridge = RemoteBridge::new();
        assert!(!bridge.is_echo("u1"));
        bridge.record_posted_uuid("u1");
        assert!(bridge.is_echo("u1"));
    }

    #[test]
    fn bridge_uuid_limit() {
        let mut bridge = RemoteBridge::new().with_uuid_limit(3);
        bridge.record_posted_uuid("a");
        bridge.record_posted_uuid("b");
        bridge.record_posted_uuid("c");
        assert!(bridge.is_echo("a"));
        bridge.record_posted_uuid("d");
        assert!(!bridge.is_echo("a"));
        assert!(bridge.is_echo("d"));
    }

    #[test]
    fn bridge_take_messages() {
        let mut bridge = RemoteBridge::new();
        bridge
            .send(
                BridgeMessage::new("ch", "a"),
                RemotePermission {
                    mode: RemotePermissionMode::Allow,
                },
                false,
                Duration::from_secs(1),
            )
            .unwrap();
        bridge
            .send(
                BridgeMessage::new("ch", "b"),
                RemotePermission {
                    mode: RemotePermissionMode::Allow,
                },
                false,
                Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(bridge.pending_count(), 2);
        let messages = bridge.take_messages();
        assert_eq!(messages.len(), 2);
        assert_eq!(bridge.pending_count(), 0);
    }

    #[test]
    fn extract_uuid_basic() {
        let payload = r#"{"type":"user","uuid":"abc-123","message":{}}"#;
        assert_eq!(
            extract_uuid_from_payload(payload),
            Some("abc-123".to_string())
        );
    }

    #[test]
    fn extract_uuid_missing() {
        assert_eq!(extract_uuid_from_payload("{}"), None);
    }
}
