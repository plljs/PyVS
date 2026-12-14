//! 统一Agent通信接口。
//!
//! 合并 mailbox.rs 和 channel.rs 为单一接口。
//! 提供点对点消息、广播、Pub/Sub订阅功能。

// Serde负责消息的跨进程序列化；通信状态使用标准集合保存路由和订阅关系。
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
// RwLock保护共享路由表，mpsc为每个Agent提供独立的异步收件通道。
use tokio::sync::{RwLock, mpsc};

/// Agent ID类型。
pub type AgentId = String;

/// 统一消息类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnifiedAgentMessage {
    /// 消息ID。
    pub id: String,
    /// 发送者Agent ID。
    pub from: AgentId,
    /// 接收者Agent ID（None表示广播）。
    pub to: Option<AgentId>,
    /// Pub/Sub主题（可选）。
    pub topic: Option<String>,
    /// 消息载荷。
    pub payload: serde_json::Value,
    /// 优先级（0最高）。
    pub priority: u8,
    /// 是否需要确认。
    pub require_ack: bool,
    /// 时间戳。
    pub timestamp: i64,
    /// 元数据。
    pub metadata: HashMap<String, String>,
}

impl UnifiedAgentMessage {
    /// 创建直接消息。
    pub fn direct(from: AgentId, to: AgentId, payload: serde_json::Value) -> Self {
        Self {
            id: format!("msg_{}", uuid::Uuid::new_v4()),
            from,
            to: Some(to),
            topic: None,
            payload,
            priority: 5,
            require_ack: false,
            timestamp: chrono::Utc::now().timestamp(),
            metadata: HashMap::new(),
        }
    }

    /// 创建广播消息。
    pub fn broadcast(from: AgentId, payload: serde_json::Value) -> Self {
        Self {
            id: format!("msg_{}", uuid::Uuid::new_v4()),
            from,
            to: None,
            topic: None,
            payload,
            priority: 3,
            require_ack: false,
            timestamp: chrono::Utc::now().timestamp(),
            metadata: HashMap::new(),
        }
    }

    /// 创建Pub/Sub消息。
    pub fn pubsub(from: AgentId, topic: String, payload: serde_json::Value) -> Self {
        Self {
            id: format!("msg_{}", uuid::Uuid::new_v4()),
            from,
            to: None,
            topic: Some(topic),
            payload,
            priority: 5,
            require_ack: false,
            timestamp: chrono::Utc::now().timestamp(),
            metadata: HashMap::new(),
        }
    }

    /// 检查是否为广播。
    pub fn is_broadcast(&self) -> bool {
        self.to.is_none() && self.topic.is_none()
    }

    /// 检查是否为Pub/Sub。
    pub fn is_pubsub(&self) -> bool {
        self.topic.is_some()
    }
}

/// 路由模式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutingMode {
    /// 点对点。
    Direct,
    /// 广播。
    Broadcast,
    /// Pub/Sub。
    PubSub(String),
}

impl UnifiedAgentMessage {
    /// 获取路由模式。
    pub fn routing_mode(&self) -> RoutingMode {
        if let Some(topic) = &self.topic {
            RoutingMode::PubSub(topic.clone())
        } else if self.to.is_none() {
            RoutingMode::Broadcast
        } else {
            RoutingMode::Direct
        }
    }
}

/// Agent消息包装。
#[derive(Debug, Clone)]
pub struct AgentMessage {
    /// 原始消息。
    pub inner: UnifiedAgentMessage,
    /// 是否已处理。
    pub processed: bool,
}

impl AgentMessage {
    /// 从UnifiedAgentMessage创建。
    pub fn from_inner(inner: UnifiedAgentMessage) -> Self {
        Self {
            inner,
            processed: false,
        }
    }

    /// 转换为UnifiedAgentMessage。
    pub fn into_inner(self) -> UnifiedAgentMessage {
        self.inner
    }

    /// 标记为已处理。
    pub fn mark_processed(&mut self) {
        self.processed = true;
    }
}

/// 通信错误。
#[derive(Debug, Clone)]
pub enum CommError {
    /// 发送失败。
    SendFailed(String),
    /// 广播失败。
    BroadcastFailed(String),
    /// 发布失败。
    PublishFailed(String),
    /// 接收超时。
    ReceiveTimeout,
    /// 未找到Agent。
    AgentNotFound(AgentId),
    /// 内部错误。
    Internal(String),
    /// 通道关闭。
    ChannelClosed,
}

impl std::fmt::Display for CommError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            Self::SendFailed(msg) => write!(f, "[{code}] Send failed: {}", msg),
            Self::BroadcastFailed(msg) => write!(f, "[{code}] Broadcast failed: {}", msg),
            Self::PublishFailed(msg) => write!(f, "[{code}] Publish failed: {}", msg),
            Self::ReceiveTimeout => write!(f, "[{code}] Receive timeout"),
            Self::AgentNotFound(id) => write!(f, "[{code}] Agent not found: {}", id),
            Self::Internal(msg) => write!(f, "[{code}] Internal error: {}", msg),
            Self::ChannelClosed => write!(f, "[{code}] Channel closed"),
        }
    }
}

impl CommError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-agent communication 子范围 0xP000C121–0xP000C127。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::SendFailed(_) => "0xP000C121",
            Self::BroadcastFailed(_) => "0xP000C122",
            Self::PublishFailed(_) => "0xP000C123",
            Self::ReceiveTimeout => "0xP000C124",
            Self::AgentNotFound(_) => "0xP000C125",
            Self::Internal(_) => "0xP000C126",
            Self::ChannelClosed => "0xP000C127",
        }
    }
}

impl std::error::Error for CommError {}

impl From<tokio::sync::oneshot::error::RecvError> for CommError {
    fn from(_err: tokio::sync::oneshot::error::RecvError) -> Self {
        CommError::ChannelClosed
    }
}

/// 通信统计。
#[derive(Debug, Clone, Default)]
pub struct CommunicationStats {
    /// 成功发送的点对点消息数。
    pub sent: u64,
    /// 成功接收并包装的消息数。
    pub received: u64,
    /// 发起广播的消息数。
    pub broadcasted: u64,
    /// 发布到主题的消息数。
    pub published: u64,
    /// 通信过程中记录的错误数。
    pub errors: u64,
}

/// 通信路由器。
pub struct CommunicationRouter {
    /// Agent通道映射。
    channels: Arc<RwLock<HashMap<AgentId, mpsc::Sender<UnifiedAgentMessage>>>>,
    /// 主题订阅者。
    topic_subscribers: Arc<RwLock<HashMap<String, HashSet<AgentId>>>>,
}

impl CommunicationRouter {
    /// 创建新的路由器。
    pub fn new() -> Self {
        Self {
            channels: Arc::new(RwLock::new(HashMap::new())),
            topic_subscribers: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 注册Agent通道。
    pub async fn register_agent(&self, agent_id: AgentId) -> mpsc::Receiver<UnifiedAgentMessage> {
        let (sender, receiver) = mpsc::channel(100);
        let mut channels = self.channels.write().await;
        channels.insert(agent_id, sender);
        receiver
    }

    /// 注销Agent。
    pub async fn unregister_agent(&self, agent_id: &AgentId) {
        self.unregister_agents(std::slice::from_ref(agent_id)).await;
    }

    async fn unregister_agents(&self, agent_ids: &[AgentId]) {
        if agent_ids.is_empty() {
            return;
        }
        let agent_ids = agent_ids.iter().collect::<HashSet<_>>();
        let mut channels = self.channels.write().await;
        channels.retain(|agent_id, _| !agent_ids.contains(agent_id));
        drop(channels);
        // 移除代理拥有的所有订阅，避免后续重新注册继承过期的主题成员关系。
        let mut subscribers = self.topic_subscribers.write().await;
        subscribers.retain(|_, members| {
            members.retain(|agent_id| !agent_ids.contains(agent_id));
            !members.is_empty()
        });
    }

    /// 订阅主题。
    pub async fn subscribe_topic(&self, agent_id: AgentId, topic: &str) -> Result<(), CommError> {
        if !self.channels.read().await.contains_key(&agent_id) {
            return Err(CommError::AgentNotFound(agent_id));
        }
        let mut subscribers = self.topic_subscribers.write().await;
        subscribers
            .entry(topic.to_string())
            .or_insert_with(HashSet::new)
            .insert(agent_id);
        Ok(())
    }

    /// 取消订阅。
    pub async fn unsubscribe_topic(&self, agent_id: AgentId, topic: &str) {
        let mut subscribers = self.topic_subscribers.write().await;
        if let Some(set) = subscribers.get_mut(topic) {
            set.remove(&agent_id);
            if set.is_empty() {
                subscribers.remove(topic);
            }
        }
    }

    /// 路由消息。
    pub async fn route_message(&self, message: UnifiedAgentMessage) -> Result<(), CommError> {
        match message.routing_mode() {
            RoutingMode::Direct => {
                // 单播只查找目标Agent；目标不存在时显式返回错误。
                if let Some(to) = message.to.clone() {
                    let sender = self
                        .channels
                        .read()
                        .await
                        .get(&to)
                        .cloned()
                        .ok_or_else(|| CommError::AgentNotFound(to.clone()))?;
                    if let Err(error) = sender.send(message).await {
                        self.unregister_agent(&to).await;
                        return Err(CommError::SendFailed(error.to_string()));
                    }
                }
            }
            RoutingMode::Broadcast => {
                // 广播复制消息，投递给当前注册的全部Agent。
                let senders = self
                    .channels
                    .read()
                    .await
                    .iter()
                    .map(|(agent_id, sender)| (agent_id.clone(), sender.clone()))
                    .collect::<Vec<_>>();
                let mut stale_agents = Vec::new();
                let mut first_error = None;
                for (agent_id, sender) in senders {
                    if let Err(error) = sender.send(message.clone()).await {
                        stale_agents.push(agent_id);
                        first_error.get_or_insert_with(|| error.to_string());
                    }
                }
                self.unregister_agents(&stale_agents).await;
                if let Some(error) = first_error {
                    return Err(CommError::BroadcastFailed(error));
                }
            }
            RoutingMode::PubSub(topic) => {
                // 主题消息仅投递给订阅该主题且仍在线的Agent。
                let agent_ids = self
                    .topic_subscribers
                    .read()
                    .await
                    .get(&topic)
                    .cloned()
                    .unwrap_or_default();
                let (senders, mut stale_agents) = {
                    let channels = self.channels.read().await;
                    let mut senders = Vec::new();
                    let mut stale = Vec::new();
                    for agent_id in agent_ids {
                        if let Some(sender) = channels.get(&agent_id) {
                            senders.push((agent_id, sender.clone()));
                        } else {
                            stale.push(agent_id);
                        }
                    }
                    (senders, stale)
                };
                let mut first_error = None;
                for (agent_id, sender) in senders {
                    if let Err(error) = sender.send(message.clone()).await {
                        stale_agents.push(agent_id);
                        first_error.get_or_insert_with(|| error.to_string());
                    }
                }
                self.unregister_agents(&stale_agents).await;
                if let Some(error) = first_error {
                    return Err(CommError::PublishFailed(error));
                }
            }
        }
        Ok(())
    }

    /// 获取活跃Agent数量。
    pub async fn active_agents(&self) -> usize {
        self.channels.read().await.len()
    }
}

impl Default for CommunicationRouter {
    fn default() -> Self {
        Self::new()
    }
}

/// 统一Agent通信接口。
#[async_trait::async_trait]
pub trait AgentCommunication: Send + Sync {
    /// 发送点对点消息。
    async fn send(&self, to: &AgentId, message: AgentMessage) -> Result<(), CommError>;

    /// 广播消息到所有Agent。
    async fn broadcast(&self, message: AgentMessage) -> Result<(), CommError>;

    /// 接收消息。
    async fn receive(&mut self) -> Result<Option<AgentMessage>, CommError>;

    /// 订阅主题。
    async fn subscribe(&self, topic: &str) -> Result<(), CommError>;

    /// 发布消息到主题。
    async fn publish(&self, topic: &str, message: AgentMessage) -> Result<(), CommError>;

    /// 获取通信统计。
    fn stats(&self) -> CommunicationStats;
}

/// 基于Channel的通信实现。
pub struct ChannelCommunication {
    /// Agent ID。
    agent_id: AgentId,
    /// 接收通道。
    receiver: mpsc::Receiver<UnifiedAgentMessage>,
    /// 路由器引用。
    router: Arc<CommunicationRouter>,
    /// 通信统计。
    stats: Arc<Mutex<CommunicationStats>>,
}

impl ChannelCommunication {
    /// 创建新的通信器。
    pub async fn new(agent_id: AgentId, router: Arc<CommunicationRouter>) -> Self {
        let receiver = router.register_agent(agent_id.clone()).await;
        Self {
            agent_id,
            receiver,
            router,
            stats: Arc::new(Mutex::new(CommunicationStats::default())),
        }
    }

    fn record_error(&self) {
        if let Ok(mut stats) = self.stats.lock() {
            stats.errors = stats.errors.saturating_add(1);
        }
    }
}

#[async_trait::async_trait]
impl AgentCommunication for ChannelCommunication {
    async fn send(&self, to: &AgentId, message: AgentMessage) -> Result<(), CommError> {
        let mut msg = message.into_inner();
        msg.from = self.agent_id.clone();
        msg.to = Some(to.clone());
        msg.topic = None;
        let result = self.router.route_message(msg).await;
        if let Ok(mut stats) = self.stats.lock() {
            if result.is_ok() {
                stats.sent = stats.sent.saturating_add(1);
            } else {
                stats.errors = stats.errors.saturating_add(1);
            }
        }
        result
    }

    async fn broadcast(&self, message: AgentMessage) -> Result<(), CommError> {
        let mut msg = message.into_inner();
        msg.from = self.agent_id.clone();
        msg.to = None;
        msg.topic = None;
        let result = self.router.route_message(msg).await;
        if let Ok(mut stats) = self.stats.lock() {
            if result.is_ok() {
                stats.broadcasted = stats.broadcasted.saturating_add(1);
            } else {
                stats.errors = stats.errors.saturating_add(1);
            }
        }
        result
    }

    async fn receive(&mut self) -> Result<Option<AgentMessage>, CommError> {
        // 非阻塞轮询底层通道；暂时没有消息时返回None而不是等待。
        match self.receiver.try_recv() {
            Ok(msg) => {
                if let Ok(mut stats) = self.stats.lock() {
                    stats.received = stats.received.saturating_add(1);
                }
                Ok(Some(AgentMessage::from_inner(msg)))
            }
            Err(mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(mpsc::error::TryRecvError::Disconnected) => {
                self.record_error();
                Err(CommError::ChannelClosed)
            }
        }
    }

    async fn subscribe(&self, topic: &str) -> Result<(), CommError> {
        self.router
            .subscribe_topic(self.agent_id.clone(), topic)
            .await
    }

    async fn publish(&self, topic: &str, message: AgentMessage) -> Result<(), CommError> {
        let mut msg = message.into_inner();
        msg.from = self.agent_id.clone();
        msg.to = None;
        msg.topic = Some(topic.to_string());
        let result = self.router.route_message(msg).await;
        if let Ok(mut stats) = self.stats.lock() {
            if result.is_ok() {
                stats.published = stats.published.saturating_add(1);
            } else {
                stats.errors = stats.errors.saturating_add(1);
            }
        }
        result
    }

    fn stats(&self) -> CommunicationStats {
        self.stats
            .lock()
            .map(|stats| stats.clone())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_direct_message() {
        let msg = UnifiedAgentMessage::direct(
            "agent-1".to_string(),
            "agent-2".to_string(),
            serde_json::json!({"text": "hello"}),
        );
        assert_eq!(msg.to, Some("agent-2".to_string()));
        assert!(!msg.is_broadcast());
    }

    #[test]
    fn test_broadcast_message() {
        let msg = UnifiedAgentMessage::broadcast(
            "agent-1".to_string(),
            serde_json::json!({"text": "hello"}),
        );
        assert!(msg.to.is_none());
        assert!(msg.is_broadcast());
    }

    #[test]
    fn test_pubsub_message() {
        let msg = UnifiedAgentMessage::pubsub(
            "agent-1".to_string(),
            "topic-1".to_string(),
            serde_json::json!({"text": "hello"}),
        );
        assert_eq!(msg.topic, Some("topic-1".to_string()));
        assert!(msg.is_pubsub());
    }

    #[test]
    fn test_routing_mode() {
        let direct =
            UnifiedAgentMessage::direct("a".to_string(), "b".to_string(), serde_json::json!({}));
        assert_eq!(direct.routing_mode(), RoutingMode::Direct);

        let broadcast = UnifiedAgentMessage::broadcast("a".to_string(), serde_json::json!({}));
        assert_eq!(broadcast.routing_mode(), RoutingMode::Broadcast);

        let pubsub =
            UnifiedAgentMessage::pubsub("a".to_string(), "t".to_string(), serde_json::json!({}));
        assert_eq!(pubsub.routing_mode(), RoutingMode::PubSub("t".to_string()));
    }

    #[tokio::test]
    async fn test_communication_router() {
        let router = Arc::new(CommunicationRouter::new());

        let comm1 = ChannelCommunication::new("agent-1".to_string(), router.clone()).await;
        let _comm2 = ChannelCommunication::new("agent-2".to_string(), router.clone()).await;

        // 发送消息
        let msg = AgentMessage::from_inner(UnifiedAgentMessage::direct(
            "agent-1".to_string(),
            "agent-2".to_string(),
            serde_json::json!({"text": "hi"}),
        ));
        comm1.send(&"agent-2".to_string(), msg).await.unwrap();

        assert_eq!(router.active_agents().await, 2);
    }

    #[tokio::test]
    async fn channel_send_preserves_message_identity_priority_ack_and_metadata() {
        let router = Arc::new(CommunicationRouter::new());
        let sender = ChannelCommunication::new("sender".to_string(), router.clone()).await;
        let mut receiver = ChannelCommunication::new("receiver".to_string(), router).await;
        let mut inner = UnifiedAgentMessage::direct(
            "untrusted-from".to_string(),
            "wrong-target".to_string(),
            serde_json::json!({"text": "hello"}),
        );
        let original_id = inner.id.clone();
        inner.priority = 1;
        inner.require_ack = true;
        inner
            .metadata
            .insert("trace_id".to_string(), "trace-123".to_string());

        sender
            .send(&"receiver".to_string(), AgentMessage::from_inner(inner))
            .await
            .unwrap();

        let received = receiver.receive().await.unwrap().unwrap().into_inner();
        assert_eq!(received.id, original_id);
        assert_eq!(received.from, "sender");
        assert_eq!(received.to.as_deref(), Some("receiver"));
        assert_eq!(received.priority, 1);
        assert!(received.require_ack);
        assert_eq!(
            received.metadata.get("trace_id").map(String::as_str),
            Some("trace-123")
        );
    }

    #[tokio::test]
    async fn broadcast_delivers_to_live_agents_and_cleans_closed_routes() {
        let router = Arc::new(CommunicationRouter::new());
        let closed_receiver = router.register_agent("closed".to_string()).await;
        drop(closed_receiver);
        let mut live_receiver = router.register_agent("live".to_string()).await;

        let result = router
            .route_message(UnifiedAgentMessage::broadcast(
                "sender".to_string(),
                serde_json::json!({"text": "still deliver"}),
            ))
            .await;

        assert!(matches!(result, Err(CommError::BroadcastFailed(_))));
        assert_eq!(
            live_receiver.try_recv().unwrap().payload["text"],
            "still deliver"
        );
        assert_eq!(router.active_agents().await, 1);
    }

    #[tokio::test]
    async fn topic_subscription_rejects_unregistered_agent() {
        let router = CommunicationRouter::new();
        assert!(matches!(
            router
                .subscribe_topic("missing".to_string(), "updates")
                .await,
            Err(CommError::AgentNotFound(agent_id)) if agent_id == "missing"
        ));
    }
}
