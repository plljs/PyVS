//! 多Agent Mailbox通信系统。
//!
//! 基于 Codex inter-agent 通信模式：
//! - Agent间消息传递
//! - Mailbox队列管理
//! - 消息路由
//! - 广播机制
//!
//! 文件名称：mailbox.rs
//! 作者：JensenLi
//! 时间：2026/6

use serde::{Deserialize, Serialize};
// HashMap保存Agent到发送端的注册表，Arc与RwLock支持异步共享访问。
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{RwLock, mpsc};
// tracing日志用于记录注册、路由和确认等生命周期事件。
use tracing::{debug, info, warn};

/// Agent ID类型。
pub type AgentId = String;

/// Mailbox消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MailboxMessage {
    /// 消息ID。
    pub id: String,
    /// 发送者Agent ID。
    pub from: AgentId,
    /// 接收者Agent ID（None表示广播）。
    pub to: Option<AgentId>,
    /// 消息类型。
    pub message_type: MailboxMessageType,
    /// 有效载荷。
    pub payload: serde_json::Value,
    /// 时间戳。
    pub timestamp: i64,
    /// 优先级（0最高）。
    pub priority: u8,
    /// 是否需要确认。
    pub require_ack: bool,
}

impl MailboxMessage {
    /// 创建新消息。
    pub fn new(
        from: AgentId,
        to: Option<AgentId>,
        message_type: MailboxMessageType,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            id: format!("msg_{}", uuid::Uuid::new_v4()),
            from,
            to,
            message_type,
            payload,
            timestamp: chrono::Utc::now().timestamp(),
            priority: 5, // 默认优先级
            require_ack: false,
        }
    }

    /// 创建广播消息。
    pub fn broadcast(
        from: AgentId,
        message_type: MailboxMessageType,
        payload: serde_json::Value,
    ) -> Self {
        Self::new(from, None, message_type, payload)
    }

    /// 设置优先级。
    pub fn with_priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }

    /// 设置需要确认。
    pub fn with_ack(mut self) -> Self {
        self.require_ack = true;
        self
    }
}

/// Mailbox消息类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum MailboxMessageType {
    /// 任务请求。
    TaskRequest {
        /// 任务描述。
        description: String,
    },
    /// 任务结果。
    TaskResult {
        /// 任务ID。
        task_id: String,
        /// 是否成功。
        success: bool,
    },
    /// 状态更新。
    StatusUpdate {
        /// 状态。
        status: AgentStatus,
    },
    /// 进度更新。
    ProgressUpdate {
        /// 进度百分比。
        percent: f64,
        /// 消息。
        message: String,
    },
    /// 错误报告。
    ErrorReport {
        /// 错误信息。
        error: String,
        /// 是否致命。
        fatal: bool,
    },
    /// 数据共享。
    DataShare {
        /// 数据键。
        key: String,
    },
    /// 自定义消息。
    Custom {
        /// 消息名称。
        name: String,
    },
}

/// Agent状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// 空闲。
    Idle,
    /// 运行中。
    Running,
    /// 等待中。
    Waiting,
    /// 已完成。
    Completed,
    /// 错误。
    Failed,
}

/// 消息确认。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageAck {
    /// 原消息ID。
    pub message_id: String,
    /// 确认者Agent ID。
    pub ack_by: AgentId,
    /// 确认时间。
    pub timestamp: i64,
    /// 确认状态。
    pub status: AckStatus,
}

/// 确认状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckStatus {
    /// 已接收。
    Received,
    /// 已处理。
    Processed,
    /// 已拒绝。
    Rejected { reason: String },
}

/// Agent Mailbox。
pub struct AgentMailbox {
    /// Agent ID。
    agent_id: AgentId,
    /// 接收通道。
    receiver: mpsc::Receiver<MailboxMessage>,
    /// 发送通道（用于内部转发）。
    sender: mpsc::Sender<MailboxMessage>,
    /// 待确认消息。
    pending_acks: Arc<Mutex<HashMap<String, MailboxMessage>>>,
    /// 消息历史。
    message_history: Arc<Mutex<Vec<MailboxMessage>>>,
    /// 最大历史大小。
    max_history: usize,
    /// 是否记录接收历史和待确认消息。
    tracking_enabled: bool,
}

impl AgentMailbox {
    /// 创建新的Mailbox。
    pub fn new(agent_id: AgentId, buffer_size: usize) -> Self {
        Self::with_tracking(agent_id, buffer_size, 100, true)
    }

    fn with_tracking(
        agent_id: AgentId,
        buffer_size: usize,
        max_history: usize,
        tracking_enabled: bool,
    ) -> Self {
        let (sender, receiver) = mpsc::channel(buffer_size);

        Self {
            agent_id,
            receiver,
            sender,
            pending_acks: Arc::new(Mutex::new(HashMap::new())),
            message_history: Arc::new(Mutex::new(Vec::new())),
            max_history: max_history.max(1),
            tracking_enabled,
        }
    }

    /// 获取发送者（用于注册到路由器）。
    pub fn sender(&self) -> mpsc::Sender<MailboxMessage> {
        self.sender.clone()
    }

    /// 接收消息。
    pub async fn recv(&mut self) -> Option<MailboxMessage> {
        let message = self.receiver.recv().await?;
        self.record_message(&message);
        Some(message)
    }

    /// 尝试接收消息（非阻塞）。
    pub fn try_recv(&mut self) -> Option<MailboxMessage> {
        let message = self.receiver.try_recv().ok()?;
        self.record_message(&message);
        Some(message)
    }

    /// 记录消息到历史。
    ///
    /// 内部方法，用于跟踪所有经过 mailbox 的消息。
    fn record_message(&self, message: &MailboxMessage) {
        if !self.tracking_enabled {
            return;
        }
        let mut history = self
            .message_history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        history.push(message.clone());

        // 限制历史大小
        if history.len() > self.max_history {
            history.remove(0);
        }
        drop(history);
        if message.require_ack {
            self.pending_acks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(message.id.clone(), message.clone());
        }
    }

    /// 发送确认。
    pub async fn send_ack(&self, message_id: &str, status: AckStatus) -> MessageAck {
        let ack = MessageAck {
            message_id: message_id.to_string(),
            ack_by: self.agent_id.clone(),
            timestamp: chrono::Utc::now().timestamp(),
            status,
        };

        // 从待确认列表移除
        self.pending_acks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(message_id);

        debug!("Sent ack for message {} from {}", message_id, self.agent_id);
        ack
    }

    /// 获取消息历史。
    pub async fn get_history(&self) -> Vec<MailboxMessage> {
        self.message_history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 清空历史。
    pub async fn clear_history(&self) {
        self.message_history
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    /// 返回尚未确认的接收消息数。
    pub fn pending_ack_count(&self) -> usize {
        self.pending_acks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }
}

/// Mailbox路由器。
pub struct MailboxRouter {
    /// Agent Mailbox映射。
    mailboxes: Arc<RwLock<HashMap<AgentId, mpsc::Sender<MailboxMessage>>>>,
}

impl MailboxRouter {
    /// 创建新的路由器。
    pub fn new(buffer_size: usize) -> Self {
        let _ = buffer_size;
        Self {
            mailboxes: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 注册Agent Mailbox。
    pub async fn register(&self, agent_id: AgentId, sender: mpsc::Sender<MailboxMessage>) {
        self.mailboxes
            .write()
            .await
            .insert(agent_id.clone(), sender);
        info!("Registered mailbox for agent: {}", agent_id);
    }

    /// 注销Agent Mailbox。
    pub async fn unregister(&self, agent_id: &AgentId) {
        self.mailboxes.write().await.remove(agent_id);
        info!("Unregistered mailbox for agent: {}", agent_id);
    }

    /// 路由消息。
    pub async fn route(&self, message: MailboxMessage) -> Result<(), String> {
        match &message.to {
            Some(to) => {
                // 单播
                let sender = self.mailboxes.read().await.get(to).cloned();
                if let Some(sender) = sender {
                    sender
                        .send(message.clone())
                        .await
                        .map_err(|e| format!("Failed to send message: {}", e))?;
                    debug!("Routed message {} to {}", message.id, to);
                } else {
                    warn!("Agent {} not found for message {}", to, message.id);
                    return Err(format!("Agent {} not found", to));
                }
            }
            None => {
                // 广播跳过发送者自身，避免Agent收到自己发出的广播副本。
                let recipients = self
                    .mailboxes
                    .read()
                    .await
                    .iter()
                    .filter(|(agent_id, _)| *agent_id != &message.from)
                    .map(|(agent_id, sender)| (agent_id.clone(), sender.clone()))
                    .collect::<Vec<_>>();
                let mut failures = Vec::new();
                for (agent_id, sender) in recipients {
                    if sender.send(message.clone()).await.is_err() {
                        failures.push(agent_id);
                    }
                }
                if !failures.is_empty() {
                    return Err(format!(
                        "Failed to broadcast message {} to: {}",
                        message.id,
                        failures.join(", ")
                    ));
                }
                debug!("Broadcast message {} from {}", message.id, message.from);
            }
        }

        Ok(())
    }

    /// 获取注册的Agent数量。
    pub async fn agent_count(&self) -> usize {
        self.mailboxes.read().await.len()
    }

    /// 获取所有Agent ID。
    pub async fn agent_ids(&self) -> Vec<AgentId> {
        self.mailboxes.read().await.keys().cloned().collect()
    }
}

/// Mailbox系统配置。
#[derive(Debug, Clone)]
pub struct MailboxConfig {
    /// 每个Mailbox的缓冲区大小。
    pub buffer_size: usize,
    /// 消息超时（毫秒）。
    pub message_timeout_ms: u64,
    /// 最大历史大小。
    pub max_history_size: usize,
    /// 是否启用消息追踪。
    pub enable_tracking: bool,
}

impl Default for MailboxConfig {
    fn default() -> Self {
        Self {
            buffer_size: 100,
            message_timeout_ms: 30000,
            max_history_size: 100,
            enable_tracking: true,
        }
    }
}

/// Mailbox系统。
pub struct MailboxSystem {
    /// 路由器。
    router: Arc<MailboxRouter>,
    /// 配置。
    config: MailboxConfig,
}

impl MailboxSystem {
    /// 创建新的Mailbox系统。
    pub fn new(config: MailboxConfig) -> Self {
        let router = MailboxRouter::new(config.buffer_size);

        Self {
            router: Arc::new(router),
            config,
        }
    }

    /// 创建Agent Mailbox。
    pub async fn create_mailbox(&self, agent_id: AgentId) -> AgentMailbox {
        let mailbox = AgentMailbox::with_tracking(
            agent_id.clone(),
            self.config.buffer_size,
            self.config.max_history_size,
            self.config.enable_tracking,
        );
        self.router.register(agent_id, mailbox.sender()).await;
        mailbox
    }

    /// 发送消息。
    pub async fn send(&self, message: MailboxMessage) -> Result<(), String> {
        tokio::time::timeout(
            std::time::Duration::from_millis(self.config.message_timeout_ms.max(1)),
            self.router.route(message),
        )
        .await
        .map_err(|_| "Mailbox send timed out".to_string())?
    }

    /// 广播消息。
    pub async fn broadcast(
        &self,
        from: AgentId,
        message_type: MailboxMessageType,
        payload: serde_json::Value,
    ) -> Result<(), String> {
        let message = MailboxMessage::broadcast(from, message_type, payload);
        self.send(message).await
    }

    /// 获取路由器。
    pub fn router(&self) -> Arc<MailboxRouter> {
        self.router.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_mailbox_system() {
        let system = MailboxSystem::new(MailboxConfig::default());

        // 创建两个Agent
        let _mailbox1 = system.create_mailbox("agent-1".to_string()).await;
        let mut mailbox2 = system.create_mailbox("agent-2".to_string()).await;

        // Agent-1 发送消息给 Agent-2
        let message = MailboxMessage::new(
            "agent-1".to_string(),
            Some("agent-2".to_string()),
            MailboxMessageType::TaskRequest {
                description: "Test task".to_string(),
            },
            serde_json::json!({}),
        );

        system.send(message).await.unwrap();

        // Agent-2 接收消息
        let received = mailbox2.recv().await;
        assert!(received.is_some());
        assert_eq!(received.unwrap().from, "agent-1");
    }

    #[tokio::test]
    async fn test_broadcast() {
        let system = MailboxSystem::new(MailboxConfig::default());

        let mut mailbox1 = system.create_mailbox("agent-1".to_string()).await;
        let mut mailbox2 = system.create_mailbox("agent-2".to_string()).await;
        let mut mailbox3 = system.create_mailbox("agent-3".to_string()).await;

        // 广播消息
        system
            .broadcast(
                "agent-1".to_string(),
                MailboxMessageType::StatusUpdate {
                    status: AgentStatus::Running,
                },
                serde_json::json!({}),
            )
            .await
            .unwrap();

        // Agent-2 和 Agent-3 应该收到消息
        let msg2 = mailbox2.recv().await;
        let msg3 = mailbox3.recv().await;

        assert!(msg2.is_some());
        assert!(msg3.is_some());

        // Agent-1 不应该收到自己的广播
        let msg1 = mailbox1.try_recv();
        assert!(msg1.is_none());
    }

    #[tokio::test]
    async fn test_message_ack() {
        let system = MailboxSystem::new(MailboxConfig::default());

        let mut mailbox = system.create_mailbox("agent-1".to_string()).await;

        let message = MailboxMessage::new(
            "agent-2".to_string(),
            Some("agent-1".to_string()),
            MailboxMessageType::TaskRequest {
                description: "Test".to_string(),
            },
            serde_json::json!({}),
        )
        .with_ack();

        system.send(message.clone()).await.unwrap();

        let received = mailbox.recv().await.unwrap();
        assert_eq!(mailbox.pending_ack_count(), 1);
        assert_eq!(mailbox.get_history().await.len(), 1);

        // 发送确认
        let ack = mailbox.send_ack(&received.id, AckStatus::Received).await;
        assert_eq!(ack.message_id, received.id);
        assert_eq!(mailbox.pending_ack_count(), 0);
    }

    #[tokio::test]
    async fn mailbox_config_controls_tracking_and_history_limit() {
        let system = MailboxSystem::new(MailboxConfig {
            max_history_size: 1,
            ..MailboxConfig::default()
        });
        let mut mailbox = system.create_mailbox("agent-1".to_string()).await;
        for index in 0..2 {
            system
                .send(MailboxMessage::new(
                    "agent-2".to_string(),
                    Some("agent-1".to_string()),
                    MailboxMessageType::Custom {
                        name: format!("message-{index}"),
                    },
                    serde_json::json!({}),
                ))
                .await
                .unwrap();
            mailbox.recv().await.unwrap();
        }
        let history = mailbox.get_history().await;
        assert_eq!(history.len(), 1);
        assert!(matches!(
            &history[0].message_type,
            MailboxMessageType::Custom { name } if name == "message-1"
        ));

        let disabled = MailboxSystem::new(MailboxConfig {
            enable_tracking: false,
            ..MailboxConfig::default()
        });
        let mut mailbox = disabled.create_mailbox("agent-3".to_string()).await;
        disabled
            .send(
                MailboxMessage::new(
                    "agent-2".to_string(),
                    Some("agent-3".to_string()),
                    MailboxMessageType::Custom {
                        name: "untracked".to_string(),
                    },
                    serde_json::json!({}),
                )
                .with_ack(),
            )
            .await
            .unwrap();
        mailbox.recv().await.unwrap();
        assert!(mailbox.get_history().await.is_empty());
        assert_eq!(mailbox.pending_ack_count(), 0);
    }
}
