//! Agent基础类型定义模块。
//!
//! 定义Agent的核心数据结构，包括AgentId、AgentStatus、
//! AgentCapability、AgentMessage等基础类型。
//!
//! 文件名称：agent.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::AgentError;
use poem_i18n::t_with_params;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Agent ID。
///
/// 该类型用于唯一标识 subagent。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AgentId(String);

impl AgentId {
    /// 创建 Agent ID。
    ///
    /// `value` 是 ID 文本；空白值会被拒绝。
    pub fn new(value: impl Into<String>) -> Result<Self, AgentError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(AgentError::InvalidInput {
                reason: t_with_params("agent.idCannotBeEmpty", &[]),
            });
        }
        Ok(Self(value))
    }

    /// 返回 ID 文本。
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Agent 状态。
///
/// 状态表达多 Agent 编排生命周期。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStatus {
    /// 空闲。
    Idle,
    /// 运行中。
    Running,
    /// 等待消息。
    WaitingForMessage,
    /// 已完成。
    Finished,
    /// 已取消。
    Cancelled,
    /// 失败。
    Failed,
}

impl AgentStatus {
    /// 返回与 TS task/agent runtime 边界兼容的状态文本。
    pub fn as_legacy_str(self) -> &'static str {
        match self {
            AgentStatus::Idle => "idle",
            AgentStatus::Running => "running",
            AgentStatus::WaitingForMessage => "waiting_for_message",
            AgentStatus::Finished => "completed",
            AgentStatus::Cancelled => "killed",
            AgentStatus::Failed => "failed",
        }
    }

    /// 读取 TS 小写值和旧 Rust derive 写出的 PascalCase 值。
    pub fn from_legacy_str(value: &str) -> Option<Self> {
        match value {
            "idle" | "Idle" => Some(AgentStatus::Idle),
            "running" | "Running" => Some(AgentStatus::Running),
            "waiting_for_message" | "waiting" | "WaitingForMessage" => {
                Some(AgentStatus::WaitingForMessage)
            }
            "completed" | "finished" | "Finished" => Some(AgentStatus::Finished),
            "killed" | "cancelled" | "canceled" | "Cancelled" => Some(AgentStatus::Cancelled),
            "failed" | "Failed" => Some(AgentStatus::Failed),
            _ => None,
        }
    }
}

impl Serialize for AgentStatus {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_legacy_str())
    }
}

impl<'de> Deserialize<'de> for AgentStatus {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::from_legacy_str(&value).ok_or_else(|| {
            serde::de::Error::custom(t_with_params("agent.unknownStatus", &[("value", &value)]))
        })
    }
}

/// Agent 定义。
///
/// 定义包含 ID、角色、提示词和是否后台运行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentSpec {
    /// Agent ID。
    pub id: AgentId,
    /// 角色名称。
    pub role: String,
    /// 提示词。
    pub prompt: String,
    /// 是否后台运行。
    pub background: bool,
    /// 能力列表。
    pub capabilities: Vec<AgentCapability>,
    /// 订阅的消息 topic 列表，用于发布-订阅通信。
    pub subscriptions: Vec<String>,
    /// 最大运行时间（秒）。
    pub max_runtime_secs: Option<u64>,
    /// 最大消息交换轮次。
    pub max_message_rounds: Option<usize>,
}

/// Agent 能力。
///
/// 描述 Agent 具备的能力，用于任务分配和协作。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentCapability {
    /// 代码阅读。
    CodeReading,
    /// 代码编写。
    CodeWriting,
    /// 代码审查。
    CodeReview,
    /// 测试。
    Testing,
    /// 文档编写。
    Documentation,
    /// 搜索。
    Search,
    /// 分析。
    Analysis,
    /// 自定义能力。
    Custom(String),
}

/// Agent 消息。
///
/// 消息用于 Agent 之间的通信。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentMessage {
    /// 发送者 ID。
    pub from: AgentId,
    /// 接收者 ID。
    pub to: AgentId,
    /// 消息内容。
    pub content: String,
    /// 消息类型。
    pub message_type: MessageType,
    /// 时间戳（毫秒）。
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingAgentMessageRecord {
    #[serde(default)]
    pub message_id: String,
    pub content: String,
    pub queued_at_ms: u64,
    pub drained_at_ms: Option<u64>,
    #[serde(default)]
    pub delivery_attempts: u32,
    #[serde(default)]
    pub leased_at_ms: Option<u64>,
    #[serde(default)]
    pub acked_at_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAgentMessageDelivery {
    pub message_id: String,
    pub content: String,
    pub attempt: u32,
}

/// One recipient in an atomic durable Agent message fan-out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingAgentMessageInput {
    pub message_id: String,
    pub to: AgentId,
    pub content: String,
}

/// Read-only delivery receipt for a pending Agent message; intentionally omits its body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingAgentMessageStatus {
    pub message_id: String,
    pub queued_at_ms: u64,
    pub delivery_attempts: u32,
    pub leased_at_ms: Option<u64>,
    pub acked_at_ms: Option<u64>,
}

/// 消息类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageType {
    /// 任务分配。
    TaskAssignment,
    /// 状态更新。
    StatusUpdate,
    /// 请求帮助。
    HelpRequest,
    /// 结果返回。
    Result,
    /// 错误报告。
    Error,
    /// 心跳。
    Heartbeat,
    /// 自定义。
    Custom(String),
}

impl MessageType {
    pub fn as_legacy_str(&self) -> Option<&'static str> {
        match self {
            MessageType::TaskAssignment => Some("task_assignment"),
            MessageType::StatusUpdate => Some("status_update"),
            MessageType::HelpRequest => Some("help_request"),
            MessageType::Result => Some("result"),
            MessageType::Error => Some("error"),
            MessageType::Heartbeat => Some("heartbeat"),
            MessageType::Custom(_) => None,
        }
    }

    pub fn from_legacy_str(value: &str) -> Self {
        match value {
            "task_assignment" | "TaskAssignment" => MessageType::TaskAssignment,
            "status_update" | "StatusUpdate" => MessageType::StatusUpdate,
            "help_request" | "HelpRequest" => MessageType::HelpRequest,
            "result" | "Result" => MessageType::Result,
            "error" | "Error" => MessageType::Error,
            "heartbeat" | "Heartbeat" => MessageType::Heartbeat,
            other => MessageType::Custom(other.to_string()),
        }
    }
}

impl Serialize for MessageType {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            MessageType::TaskAssignment => serializer.serialize_str("task_assignment"),
            MessageType::StatusUpdate => serializer.serialize_str("status_update"),
            MessageType::HelpRequest => serializer.serialize_str("help_request"),
            MessageType::Result => serializer.serialize_str("result"),
            MessageType::Error => serializer.serialize_str("error"),
            MessageType::Heartbeat => serializer.serialize_str("heartbeat"),
            MessageType::Custom(value) => serializer.serialize_str(value),
        }
    }
}

impl<'de> Deserialize<'de> for MessageType {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Ok(Self::from_legacy_str(&value))
    }
}

/// Agent 预算预留。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentBudgetReservation {
    pub tokens: u64,
    pub cost_microusd: u64,
}

/// Agent 运行记录。
///
/// 运行记录保存 Agent 定义、状态和输出摘要。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentRun {
    /// Agent 定义。
    pub spec: AgentSpec,
    /// Agent 状态。
    pub status: AgentStatus,
    /// 输出摘要。
    pub output: String,
    /// 收到的消息。
    pub inbox: Vec<AgentMessage>,
    /// 发送的消息。
    pub outbox: Vec<AgentMessage>,
    /// 后台 resume 时待注入的用户消息。
    #[serde(default)]
    pub pending_messages: Vec<String>,
    #[serde(default)]
    pub pending_message_history: Vec<PendingAgentMessageRecord>,
    /// 是否已经被后台化。
    ///
    /// TS `LocalAgentTask` 区分 `selectedAgent.background` 这类定义属性和
    /// `isBackgrounded` 运行时状态：前台 agent 可以在运行中转入后台。
    #[serde(default)]
    pub is_backgrounded: bool,
    /// 开始时间。
    pub started_at_ms: Option<u64>,
    /// 结束时间。
    pub finished_at_ms: Option<u64>,
    /// 错误信息。
    pub error: Option<String>,
    /// 完成的子任务数。
    pub completed_subtasks: usize,
    /// 总子任务数。
    pub total_subtasks: usize,
    /// 生产控制平面使用的持久化父子关系。
    #[serde(default)]
    pub control_parent: Option<AgentId>,
    /// 用于生成任务预算的持久化递归深度。
    #[serde(default)]
    pub control_depth: usize,
    /// 持久化累计 token 用量。
    #[serde(default)]
    pub control_tokens_used: u64,
    /// 持久化累计费用，单位为微美元。
    #[serde(default)]
    pub control_cost_microusd: u64,
    /// 按稳定请求 ID 保存的持久化进行中请求预留。
    #[serde(default)]
    pub control_budget_reservations: std::collections::BTreeMap<String, AgentBudgetReservation>,
    /// 用于邮箱去重的持久化消息 ID 集合。
    #[serde(default)]
    pub control_message_ids: std::collections::BTreeSet<String>,
}

impl AgentRun {
    /// 是否正在运行。
    pub fn is_running(&self) -> bool {
        matches!(
            self.status,
            AgentStatus::Running | AgentStatus::WaitingForMessage
        )
    }

    /// 是否已完成（成功或失败）。
    pub fn is_terminal(&self) -> bool {
        matches!(
            self.status,
            AgentStatus::Finished | AgentStatus::Cancelled | AgentStatus::Failed
        )
    }

    /// 进度百分比 (0-100)。
    pub fn progress_percent(&self) -> u8 {
        if self.total_subtasks == 0 {
            return if self.is_terminal() { 100 } else { 0 };
        }
        ((self.completed_subtasks as f64 / self.total_subtasks as f64) * 100.0).min(100.0) as u8
    }

    /// 运行时长（毫秒）。
    pub fn runtime_ms(&self) -> Option<u64> {
        let start = self.started_at_ms?;
        let end = self.finished_at_ms.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64
        });
        Some(end.saturating_sub(start))
    }

    /// 未读消息数。
    pub fn unread_count(&self) -> usize {
        self.inbox.len()
    }

    /// 是否已后台化。
    pub fn is_backgrounded(&self) -> bool {
        self.is_backgrounded
    }
}

/// Agent 生命周期事件。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AgentLifecycleEvent {
    /// Agent 已创建。
    Created { id: AgentId },
    /// Agent 已启动。
    Started { id: AgentId },
    /// Agent 收到消息。
    MessageReceived { id: AgentId, from: AgentId },
    /// Agent 发送消息。
    MessageSent { id: AgentId, to: AgentId },
    /// Agent 进度更新。
    ProgressUpdated { id: AgentId, percent: u8 },
    /// Agent 完成。
    Finished { id: AgentId },
    /// Agent 失败。
    Failed { id: AgentId, error: String },
    /// Agent 被取消。
    Cancelled { id: AgentId },
    /// Agent 已转入后台。
    Backgrounded { id: AgentId },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentLifecycleEventPage {
    pub cursor: u64,
    pub next_cursor: u64,
    pub total_events: u64,
    pub events: Vec<AgentLifecycleEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentMailboxSnapshot {
    pub agent_id: AgentId,
    pub unread: Vec<AgentMessage>,
    pub sent: Vec<AgentMessage>,
    pub pending: Vec<String>,
    pub pending_history: Vec<PendingAgentMessageRecord>,
}

/// Agent 通信协议。
///
/// 定义 Agent 之间如何交换消息。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CommunicationProtocol {
    /// 直接消息（点对点）。
    #[default]
    Direct,
    /// 广播（发送给所有 Agent）。
    Broadcast,
    /// 请求-响应。
    RequestResponse,
    /// 发布-订阅。
    PubSub { topic: String },
}
