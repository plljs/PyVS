//! 输入队列系统。
//!
//! 基于 Codex input_queue 模式实现：
//! - 用户输入队列
//! - Inter-Agent 通信
//! - 邮箱投递
//! - Turn 边界处理
//!
//! 文件名称：input_queue.rs
//! 作者：JensenLi
//! 时间：2026/6

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock, watch};
use tracing::debug;

/// Turn输入类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum TurnInput {
    /// 用户输入。
    UserInput {
        /// 输入ID。
        id: String,
        /// 输入内容。
        content: Vec<UserInput>,
        /// 客户端ID（可选）。
        client_id: Option<String>,
    },
    /// 响应项目。
    ResponseItem(ResponseItem),
    /// Inter-Agent 通信。
    InterAgentCommunication(InterAgentCommunication),
}

/// 用户输入。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserInput {
    /// 输入类型。
    pub input_type: UserInputType,
    /// 内容。
    pub content: String,
    /// 时间戳。
    pub timestamp: i64,
}

impl UserInput {
    /// 创建文本输入。
    pub fn text(content: impl Into<String>) -> Self {
        Self {
            input_type: UserInputType::Text,
            content: content.into(),
            timestamp: chrono::Utc::now().timestamp(),
        }
    }

    /// 创建文件输入。
    pub fn file(path: impl Into<String>) -> Self {
        Self {
            input_type: UserInputType::File,
            content: path.into(),
            timestamp: chrono::Utc::now().timestamp(),
        }
    }
}

/// 用户输入类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserInputType {
    /// 文本输入。
    Text,
    /// 文件输入。
    File,
    /// 图片输入。
    Image,
    /// 语音输入。
    Audio,
}

/// 响应项目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseItem {
    /// 项目ID。
    pub id: String,
    /// 项目类型。
    pub item_type: ResponseItemType,
    /// 内容。
    pub content: String,
}

/// 响应项目类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseItemType {
    /// 文本。
    Text,
    /// 工具调用。
    ToolCall,
    /// 工具结果。
    ToolResult,
    /// 错误。
    Error,
}

/// Inter-Agent 通信。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InterAgentCommunication {
    /// 发送者Agent ID。
    pub from_agent_id: String,
    /// 接收者Agent ID（可选，None表示广播）。
    pub to_agent_id: Option<String>,
    /// 消息内容。
    pub message: AgentMessage,
    /// 投递阶段。
    pub delivery_phase: MailboxDeliveryPhase,
}

/// Agent消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentMessage {
    /// 消息ID。
    pub id: String,
    /// 消息类型。
    pub message_type: AgentMessageType,
    /// 有效载荷。
    pub payload: serde_json::Value,
}

/// Agent消息类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentMessageType {
    /// 任务请求。
    TaskRequest,
    /// 任务结果。
    TaskResult,
    /// 状态更新。
    StatusUpdate,
    /// 自定义消息。
    Custom,
}

/// 邮箱投递阶段。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MailboxDeliveryPhase {
    /// 下一个Turn。
    NextTurn,
    /// 当前Turn。
    CurrentTurn,
}

/// 输入队列活动。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InputQueueActivity {
    /// 新输入到达。
    NewInput,
    /// 新邮箱消息。
    NewMail,
    /// 输入被消费。
    Consumed,
}

/// 输入队列。
pub struct InputQueue {
    /// 活动通知发送者。
    activity_tx: watch::Sender<InputQueueActivity>,
    /// 活动通知接收者。
    activity_rx: watch::Receiver<InputQueueActivity>,
    /// 待处理的邮箱消息。
    mailbox_pending_mails: Mutex<VecDeque<InterAgentCommunication>>,
    /// 输入缓冲区。
    input_buffer: Mutex<VecDeque<TurnInput>>,
    /// 是否已关闭。
    is_closed: RwLock<bool>,
}

impl InputQueue {
    /// 创建新的输入队列。
    pub fn new() -> Self {
        let (activity_tx, activity_rx) = watch::channel(InputQueueActivity::NewInput);

        Self {
            activity_tx,
            activity_rx,
            mailbox_pending_mails: Mutex::new(VecDeque::<InterAgentCommunication>::new()),
            input_buffer: Mutex::new(VecDeque::<TurnInput>::new()),
            is_closed: RwLock::new(false),
        }
    }

    /// 订阅队列活动。
    pub async fn subscribe_activity(
        &self,
    ) -> (
        watch::Receiver<InputQueueActivity>,
        Option<InputQueueActivity>,
    ) {
        let rx = self.activity_rx.clone();
        let current = self.activity_rx.borrow().clone();
        (rx, Some(current))
    }

    /// 添加用户输入。
    pub async fn push_user_input(&self, input: Vec<UserInput>, client_id: Option<String>) {
        let turn_input = TurnInput::UserInput {
            id: format!("ui_{}", chrono::Utc::now().timestamp_millis()),
            content: input,
            client_id,
        };

        self.input_buffer.lock().await.push_back(turn_input);
        let _ = self.activity_tx.send(InputQueueActivity::NewInput);
        debug!("Pushed user input to queue");
    }

    /// 添加响应项目。
    pub async fn push_response_item(&self, item: ResponseItem) {
        let turn_input = TurnInput::ResponseItem(item);
        self.input_buffer.lock().await.push_back(turn_input);
        let _ = self.activity_tx.send(InputQueueActivity::NewInput);
    }

    /// 投递邮箱消息。
    pub async fn deliver_mail(&self, mail: InterAgentCommunication) {
        match mail.delivery_phase {
            MailboxDeliveryPhase::CurrentTurn => {
                // 立即投递到输入缓冲区
                let turn_input = TurnInput::InterAgentCommunication(mail);
                self.input_buffer.lock().await.push_back(turn_input);
                let _ = self.activity_tx.send(InputQueueActivity::NewMail);
            }
            MailboxDeliveryPhase::NextTurn => {
                // 投递到待处理邮箱
                self.mailbox_pending_mails.lock().await.push_back(mail);
                let _ = self.activity_tx.send(InputQueueActivity::NewMail);
            }
        }
        debug!("Delivered inter-agent communication");
    }

    /// 获取待处理的输入。
    pub async fn get_pending_input(&self, active_turn: Option<&str>) -> Vec<TurnInput> {
        let mut inputs = Vec::new();

        // 1. 从输入缓冲区获取
        {
            let mut buffer = self.input_buffer.lock().await;
            while let Some(input) = buffer.pop_front() {
                inputs.push(input);
            }
        }

        // 2. 如果有活动Turn，投递待处理邮箱消息
        if active_turn.is_some() {
            let mut mailbox = self.mailbox_pending_mails.lock().await;
            while let Some(mail) = mailbox.pop_front() {
                inputs.push(TurnInput::InterAgentCommunication(mail));
            }
        }

        if !inputs.is_empty() {
            let _ = self.activity_tx.send(InputQueueActivity::Consumed);
        }

        inputs
    }

    /// 检查是否有待处理输入。
    pub async fn has_pending_input(&self) -> bool {
        !self.input_buffer.lock().await.is_empty()
            || !self.mailbox_pending_mails.lock().await.is_empty()
    }

    /// 获取待处理邮箱数量。
    pub async fn pending_mail_count(&self) -> usize {
        self.mailbox_pending_mails.lock().await.len()
    }

    /// 清空队列。
    pub async fn clear(&self) {
        self.input_buffer.lock().await.clear();
        self.mailbox_pending_mails.lock().await.clear();
    }

    /// 关闭队列。
    pub async fn close(&self) {
        *self.is_closed.write().await = true;
        self.clear().await;
    }

    /// 检查是否已关闭。
    pub async fn is_closed(&self) -> bool {
        *self.is_closed.read().await
    }

    /// 等待新输入。
    pub async fn wait_for_input(&self, timeout: Duration) -> Option<InputQueueActivity> {
        let mut rx = self.activity_rx.clone();

        match tokio::time::timeout(timeout, rx.changed()).await {
            Ok(Ok(())) => Some(rx.borrow().clone()),
            _ => None,
        }
    }
}

impl Default for InputQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// 输入队列配置。
#[derive(Debug, Clone)]
pub struct InputQueueConfig {
    /// 最大缓冲区大小。
    pub max_buffer_size: usize,
    /// 最大邮箱大小。
    pub max_mailbox_size: usize,
    /// 等待超时（毫秒）。
    pub wait_timeout_ms: u64,
}

impl Default for InputQueueConfig {
    fn default() -> Self {
        Self {
            max_buffer_size: 100,
            max_mailbox_size: 50,
            wait_timeout_ms: 1000,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_push_user_input() {
        let queue = InputQueue::new();

        let input = vec![UserInput::text("Hello")];
        queue.push_user_input(input, None).await;

        assert!(queue.has_pending_input().await);

        let pending = queue.get_pending_input(None).await;
        assert_eq!(pending.len(), 1);
    }

    #[tokio::test]
    async fn test_inter_agent_mail() {
        let queue = InputQueue::new();

        let mail = InterAgentCommunication {
            from_agent_id: "agent-1".to_string(),
            to_agent_id: Some("agent-2".to_string()),
            message: AgentMessage {
                id: "msg-1".to_string(),
                message_type: AgentMessageType::TaskRequest,
                payload: serde_json::json!({"task": "compute"}),
            },
            delivery_phase: MailboxDeliveryPhase::NextTurn,
        };

        queue.deliver_mail(mail).await;

        assert_eq!(queue.pending_mail_count().await, 1);

        // 获取待处理输入（有活动Turn时应该投递）
        let pending = queue.get_pending_input(Some("turn-1")).await;
        assert_eq!(pending.len(), 1);
    }

    #[tokio::test]
    async fn test_wait_for_input() {
        let queue = Arc::new(InputQueue::new());

        // 在后台添加输入
        let q = queue.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            q.push_user_input(vec![UserInput::text("test")], None).await;
        });

        let result = queue.wait_for_input(Duration::from_millis(100)).await;
        assert!(result.is_some());
    }
}
