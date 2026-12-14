//! Agent 控制平面：统一管理子 Agent 的生命周期、预算、邮箱通信与状态等待。
//!
//! 模块职责包括：在父子关系和并发上限下注册 Agent；执行生命周期状态转移；
//! 对 token、费用和墙钟时间进行预算检查；通过有界邮箱发送/接收控制消息；
//! 并向调用方提供快照与终态等待能力。这里的状态与消息账本和
//! `AgentOrchestrator` 保持同步，但控制平面自身负责并发访问与预算门禁。

use crate::{AgentError, AgentId, AgentOrchestrator, AgentSpec, AgentStatus, MessageType};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, Notify, mpsc};

/// 单个 Agent 可消耗的递归、并发、token、费用和墙钟时间预算。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentBudget {
    /// 允许的最大父子递归深度。
    pub max_depth: usize,
    /// 单个父 Agent 同时存活的最大子 Agent 数量。
    pub max_concurrent_children: usize,
    /// Agent 可消耗的最大 token 数。
    pub max_tokens: u64,
    /// Agent 可产生的最大美元费用。
    pub max_cost_usd: f64,
    /// Agent 从注册开始允许运行的最长墙钟时间。
    pub max_wall_time: Duration,
}

impl Default for AgentBudget {
    fn default() -> Self {
        Self {
            max_depth: 4,
            max_concurrent_children: 8,
            // 子智能体的上下文包含父会话历史、工具调用结果以及 MCP 返回内容。
            // 200k/$25 在真实的 CAD/MCP 工作流中会在第一次工具轮次后误触发，
            // 尤其是父子智能体共享同一条 lineage 时。保留硬上限机制，但把默认
            // 值提高到足以覆盖完整工作流；调用方仍可通过显式 AgentBudget 覆盖。
            max_tokens: 1_000_000,
            max_cost_usd: 100.0,
            max_wall_time: Duration::from_secs(60 * 60),
        }
    }
}

/// 会话（即单个控制平面实例）级别的总预算，约束所有 Agent 的用量之和。
/// 默认两个字段均为 `None`，即不限制，行为与未启用时完全一致。
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SessionBudget {
    /// 会话内全部 Agent 合计可消耗的 token 上限；`None` 表示不限。
    pub max_tokens: Option<u64>,
    /// 会话内全部 Agent 合计可产生的费用上限（美元）；`None` 表示不限。
    pub max_cost_usd: Option<f64>,
}

/// 会话总预算达到上限的该比例时输出一次警告日志。
const SESSION_WARN_RATIO: f64 = 0.8;

/// 判断用量从 `prev` 增长到 `next` 时是否跨过 `limit * SESSION_WARN_RATIO` 阈值。
fn crossed_warn_threshold(prev: f64, next: f64, limit: f64) -> bool {
    let threshold = limit * SESSION_WARN_RATIO;
    prev < threshold && next >= threshold
}

/// Agent 生命周期：注册、运行、暂停及四种终态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlAgentState {
    Registered,
    Running,
    Suspended,
    Completed,
    Failed,
    Cancelled,
    Closed,
}

impl ControlAgentState {
    /// 判断状态是否已经结束；终态不能再接收消息或创建子 Agent。
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Closed
        )
    }
}

/// Agent 之间传递的带唯一 ID 控制消息；ID 用于去重和失败回滚。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlMessage {
    /// 用于幂等去重的消息标识。
    pub id: String,
    /// 发送方 Agent。
    pub from: AgentId,
    /// 接收方 Agent。
    pub to: AgentId,
    /// 控制消息正文。
    pub content: String,
    /// 编排器使用的消息分类。
    pub message_type: MessageType,
}

/// 对外暴露的 Agent 只读状态与累计用量快照。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentControlSnapshot {
    /// Agent 标识。
    pub id: AgentId,
    /// 直接父 Agent；根 Agent 没有父节点。
    pub parent: Option<AgentId>,
    /// 从根 Agent 开始计算的递归层级。
    pub depth: usize,
    /// 当前生命周期状态。
    pub state: ControlAgentState,
    /// 已累计消耗的 token。
    pub tokens_used: u64,
    /// 已累计产生的费用（美元）。
    pub cost_usd: f64,
}

/// 控制平面内部的单个 Agent 记录，包含邮箱、状态通知器和预算计数器。
struct ControlAgent {
    parent: Option<AgentId>,
    depth: usize,
    state: ControlAgentState,
    started_at: Instant,
    tokens_used: u64,
    cost_usd: f64,
    sender: mpsc::Sender<ControlMessage>,
    receiver: Arc<Mutex<mpsc::Receiver<ControlMessage>>>,
    changed: Arc<Notify>,
}

/// 受同一 `Arc` 保护的共享状态；锁的粒度分别覆盖 Agent、编排器和消息 ID。
struct Inner {
    budget: AgentBudget,
    session_budget: SessionBudget,
    send_timeout: Duration,
    orchestrator: Mutex<AgentOrchestrator>,
    agents: Mutex<HashMap<AgentId, ControlAgent>>,
    message_ids: Mutex<HashSet<String>>,
}

/// 可克隆的控制平面句柄；克隆只增加共享引用，不复制 Agent 状态。
#[derive(Clone)]
pub struct AgentControlPlane {
    inner: Arc<Inner>,
}

impl AgentControlPlane {
    /// 使用指定预算、邮箱容量和发送超时创建控制平面。
    pub fn new(budget: AgentBudget, mailbox_capacity: usize, send_timeout: Duration) -> Self {
        Self::with_capacity(budget, mailbox_capacity, send_timeout)
    }

    /// 以显式邮箱容量初始化；容量为零会直接触发断言。
    pub fn with_capacity(
        budget: AgentBudget,
        mailbox_capacity: usize,
        send_timeout: Duration,
    ) -> Self {
        Self::with_session_budget(
            budget,
            mailbox_capacity,
            send_timeout,
            SessionBudget::default(),
        )
    }

    /// 以显式会话级总预算创建控制平面；`SessionBudget::default()` 表示不限制。
    pub fn with_session_budget(
        budget: AgentBudget,
        mailbox_capacity: usize,
        send_timeout: Duration,
        session_budget: SessionBudget,
    ) -> Self {
        assert!(
            mailbox_capacity > 0,
            "mailbox capacity must be greater than zero"
        );
        assert!(
            session_budget
                .max_cost_usd
                .is_none_or(|cost| cost.is_finite() && cost >= 0.0),
            "session cost budget must be finite and non-negative"
        );
        Self {
            inner: Arc::new(Inner {
                budget,
                session_budget,
                send_timeout,
                orchestrator: Mutex::new(AgentOrchestrator::new()),
                agents: Mutex::new(HashMap::new()),
                message_ids: Mutex::new(HashSet::new()),
            }),
        }
    }

    /// 注册 Agent，并校验父 Agent、递归深度和并发子 Agent 预算。
    pub async fn spawn(
        &self,
        parent: Option<&AgentId>,
        spec: AgentSpec,
        mailbox_capacity: usize,
    ) -> Result<(), AgentError> {
        if mailbox_capacity == 0 {
            return Err(AgentError::InvalidInput {
                reason: "mailbox capacity must be greater than zero".to_string(),
            });
        }
        let depth = {
            let agents = self.inner.agents.lock().await;
            if agents.contains_key(&spec.id) {
                return Err(AgentError::InvalidInput {
                    reason: format!("duplicate agent id: {}", spec.id.as_str()),
                });
            }
            match parent {
                Some(parent_id) => {
                    let parent_agent =
                        agents.get(parent_id).ok_or_else(|| AgentError::NotFound {
                            id: parent_id.as_str().to_string(),
                        })?;
                    if parent_agent.state.is_terminal() {
                        return Err(AgentError::InvalidInput {
                            reason: "terminal parent cannot spawn children".to_string(),
                        });
                    }
                    let children = agents
                        .values()
                        .filter(|agent| {
                            agent.parent.as_ref() == Some(parent_id) && !agent.state.is_terminal()
                        })
                        .count();
                    if children >= self.inner.budget.max_concurrent_children {
                        return Err(AgentError::ExecutionFailed {
                            reason: "concurrent child budget exhausted".to_string(),
                        });
                    }
                    parent_agent.depth + 1
                }
                None => 0,
            }
        };
        if depth > self.inner.budget.max_depth {
            return Err(AgentError::ExecutionFailed {
                reason: "agent recursion depth budget exhausted".to_string(),
            });
        }

        self.inner
            .orchestrator
            .lock()
            .await
            .fork(spec.clone(), true)?;
        let (sender, receiver) = mpsc::channel(mailbox_capacity);
        self.inner.agents.lock().await.insert(
            spec.id,
            ControlAgent {
                parent: parent.cloned(),
                depth,
                state: ControlAgentState::Registered,
                started_at: Instant::now(),
                tokens_used: 0,
                cost_usd: 0.0,
                sender,
                receiver: Arc::new(Mutex::new(receiver)),
                changed: Arc::new(Notify::new()),
            },
        );
        Ok(())
    }

    /// 将已注册 Agent 转为运行态，并同步编排器运行记录。
    pub async fn start(&self, id: &AgentId) -> Result<(), AgentError> {
        self.transition(
            id,
            &[ControlAgentState::Registered],
            ControlAgentState::Running,
        )
        .await?;
        self.inner
            .orchestrator
            .lock()
            .await
            .run(id, false, Duration::from_secs(1))
    }

    /// 暂停运行中的 Agent，并将编排器状态改为等待消息。
    pub async fn suspend(&self, id: &AgentId) -> Result<(), AgentError> {
        self.transition(
            id,
            &[ControlAgentState::Running],
            ControlAgentState::Suspended,
        )
        .await?;
        let mut orchestrator = self.inner.orchestrator.lock().await;
        orchestrator
            .get_run_mut(id)
            .ok_or_else(|| AgentError::NotFound {
                id: id.as_str().to_string(),
            })?
            .status = AgentStatus::WaitingForMessage;
        Ok(())
    }

    /// 恢复暂停的 Agent，并同步编排器为运行态。
    pub async fn resume(&self, id: &AgentId) -> Result<(), AgentError> {
        self.transition(
            id,
            &[ControlAgentState::Suspended],
            ControlAgentState::Running,
        )
        .await?;
        let mut orchestrator = self.inner.orchestrator.lock().await;
        orchestrator
            .get_run_mut(id)
            .ok_or_else(|| AgentError::NotFound {
                id: id.as_str().to_string(),
            })?
            .status = AgentStatus::Running;
        Ok(())
    }

    /// 将运行中或暂停的 Agent 标记为成功完成。
    pub async fn complete(&self, id: &AgentId) -> Result<(), AgentError> {
        self.transition(
            id,
            &[ControlAgentState::Running, ControlAgentState::Suspended],
            ControlAgentState::Completed,
        )
        .await?;
        self.inner.orchestrator.lock().await.mark_finished(id)
    }

    /// 将已完成的 Agent 重新打开为运行态。只允许 `Completed -> Running`；
    /// Failed、Cancelled、Closed 等其它状态返回 `InvalidStateTransition`。
    pub async fn reopen(&self, id: &AgentId) -> Result<(), AgentError> {
        self.transition(
            id,
            &[ControlAgentState::Completed],
            ControlAgentState::Running,
        )
        .await?;
        self.inner.orchestrator.lock().await.reopen_finished(id)
    }

    /// 将运行中或暂停的 Agent 标记为失败，并记录失败原因。
    pub async fn fail(&self, id: &AgentId, reason: impl Into<String>) -> Result<(), AgentError> {
        self.transition(
            id,
            &[ControlAgentState::Running, ControlAgentState::Suspended],
            ControlAgentState::Failed,
        )
        .await?;
        self.inner.orchestrator.lock().await.mark_failed(id, reason)
    }

    /// 递归取消 Agent 及其全部后代。根 Agent 不可取消时返回错误；后代中已结束的
    /// Agent 会被跳过，其余处于可取消状态的后代一并进入 `Cancelled` 并通知编排器。
    pub async fn cancel(&self, id: &AgentId) -> Result<(), AgentError> {
        let cancelled = {
            let mut agents = self.inner.agents.lock().await;
            self.ensure_wall_time(&agents, id)?;
            let root_state = agents
                .get(id)
                .ok_or_else(|| AgentError::NotFound {
                    id: id.as_str().to_string(),
                })?
                .state;
            if !is_cancellable(root_state) {
                return Err(AgentError::InvalidStateTransition {
                    from: root_state,
                    to: ControlAgentState::Cancelled,
                });
            }
            let mut cancelled = Vec::new();
            for target in subtree_ids(&agents, id) {
                if let Some(agent) = agents.get_mut(&target)
                    && is_cancellable(agent.state)
                {
                    agent.state = ControlAgentState::Cancelled;
                    agent.changed.notify_waiters();
                    cancelled.push(target);
                }
            }
            cancelled
        };
        let mut orchestrator = self.inner.orchestrator.lock().await;
        for target in &cancelled {
            orchestrator.cancel(target)?;
        }
        Ok(())
    }

    /// 返回会话内所有 Agent 合计的 `(token 数, 费用美元)` 用量。
    pub async fn session_usage(&self) -> (u64, f64) {
        let agents = self.inner.agents.lock().await;
        session_totals(&agents)
    }

    /// 关闭已完成、失败或取消的 Agent；关闭是生命周期最后一步。
    pub async fn close(&self, id: &AgentId) -> Result<(), AgentError> {
        self.transition(
            id,
            &[
                ControlAgentState::Completed,
                ControlAgentState::Failed,
                ControlAgentState::Cancelled,
            ],
            ControlAgentState::Closed,
        )
        .await
    }

    /// 累加 token 与费用用量；先检查墙钟时间，再拒绝超出任一预算的扣费。
    pub async fn charge(&self, id: &AgentId, tokens: u64, cost_usd: f64) -> Result<(), AgentError> {
        if !cost_usd.is_finite() || cost_usd < 0.0 {
            return Err(AgentError::InvalidInput {
                reason: "cost must be finite and non-negative".to_string(),
            });
        }
        let mut agents = self.inner.agents.lock().await;
        self.ensure_wall_time(&agents, id)?;
        let agent = agents.get(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        let next_tokens = agent.tokens_used.saturating_add(tokens);
        let next_cost = agent.cost_usd + cost_usd;
        if next_tokens > self.inner.budget.max_tokens || next_cost > self.inner.budget.max_cost_usd
        {
            // 将美元费用转换为整数美分，构造类型安全的预算超限错误
            let cost_cents = (next_cost * 100.0).round() as u64;
            return Err(AgentError::budget_exceeded(next_tokens, cost_cents));
        }

        // 会话级总预算：先计算扣费后的会话合计，超限则拒绝且不修改任何计数。
        let session = &self.inner.session_budget;
        let (prev_session_tokens, prev_session_cost) = session_totals(&agents);
        let next_session_tokens = prev_session_tokens.saturating_add(tokens);
        let next_session_cost = prev_session_cost + cost_usd;
        if session
            .max_tokens
            .is_some_and(|max| next_session_tokens > max)
            || session
                .max_cost_usd
                .is_some_and(|max| next_session_cost > max)
        {
            let cost_cents = (next_session_cost * 100.0).round() as u64;
            return Err(AgentError::budget_exceeded(next_session_tokens, cost_cents));
        }
        if let Some(max) = session.max_tokens
            && crossed_warn_threshold(
                prev_session_tokens as f64,
                next_session_tokens as f64,
                max as f64,
            )
        {
            tracing::warn!(
                used = next_session_tokens,
                limit = max,
                "session token budget reached {}%",
                (SESSION_WARN_RATIO * 100.0) as u32
            );
        }
        if let Some(max) = session.max_cost_usd
            && crossed_warn_threshold(prev_session_cost, next_session_cost, max)
        {
            tracing::warn!(
                used_usd = next_session_cost,
                limit_usd = max,
                "session cost budget reached {}%",
                (SESSION_WARN_RATIO * 100.0) as u32
            );
        }

        let agent = agents.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        agent.tokens_used = next_tokens;
        agent.cost_usd = next_cost;
        Ok(())
    }

    /// 发送消息：校验双方时间与接收态、登记消息 ID，再在有界邮箱上施加超时背压。
    pub async fn send(&self, message: ControlMessage) -> Result<(), AgentError> {
        {
            let agents = self.inner.agents.lock().await;
            self.ensure_wall_time(&agents, &message.from)?;
            self.ensure_wall_time(&agents, &message.to)?;
            let recipient = agents
                .get(&message.to)
                .ok_or_else(|| AgentError::NotFound {
                    id: message.to.as_str().to_string(),
                })?;
            if recipient.state.is_terminal() {
                return Err(AgentError::InvalidInput {
                    reason: "cannot send to terminal agent".to_string(),
                });
            }
        }
        {
            let mut ids = self.inner.message_ids.lock().await;
            if !ids.insert(message.id.clone()) {
                return Err(AgentError::InvalidInput {
                    reason: format!("duplicate message id: {}", message.id),
                });
            }
        }
        let sender = {
            let agents = self.inner.agents.lock().await;
            agents
                .get(&message.to)
                .map(|agent| agent.sender.clone())
                .ok_or_else(|| AgentError::InvalidInput {
                    reason: format!("target agent not found: {:?}", message.to),
                })?
        };
        let result =
            tokio::time::timeout(self.inner.send_timeout, sender.send(message.clone())).await;
        if !matches!(result, Ok(Ok(()))) {
            self.inner.message_ids.lock().await.remove(&message.id);
            return match result {
                // 发送超时或邮箱关闭时释放 ID，使调用方可以重试同一消息。
                Err(_) => Err(AgentError::TimedOut),
                Ok(Err(_)) => Err(AgentError::ExecutionFailed {
                    reason: "recipient mailbox closed".to_string(),
                }),
                Ok(Ok(())) => {
                    // 外层 `!matches!` 已排除其他状态，因此该分支按逻辑不可达。
                    // 已将其过滤掉，但仍保留为显式后备分支，以满足编译器穷尽性检查。
                    tracing::warn!("send_message: unexpected Ok(Ok(())) bypassed outer guard");
                    Err(AgentError::ExecutionFailed {
                        reason: "internal message send state inconsistency".to_string(),
                    })
                }
            };
        }
        self.inner.orchestrator.lock().await.send_message(
            &message.from,
            &message.to,
            message.content,
            message.message_type,
        )?;
        Ok(())
    }

    /// 从指定 Agent 的邮箱接收一条消息；超时返回 `TimedOut`，邮箱关闭返回 `None`。
    pub async fn recv(
        &self,
        id: &AgentId,
        timeout: Duration,
    ) -> Result<Option<ControlMessage>, AgentError> {
        let receiver = {
            let agents = self.inner.agents.lock().await;
            self.ensure_wall_time(&agents, id)?;
            agents
                .get(id)
                .ok_or_else(|| AgentError::NotFound {
                    id: id.as_str().to_string(),
                })?
                .receiver
                .clone()
        };
        match tokio::time::timeout(timeout, receiver.lock().await.recv()).await {
            Ok(message) => Ok(message),
            Err(_) => Err(AgentError::TimedOut),
        }
    }

    /// 等待 Agent 进入任一终态；每次状态通知后重新计算剩余超时。
    pub async fn wait(
        &self,
        id: &AgentId,
        timeout: Duration,
    ) -> Result<ControlAgentState, AgentError> {
        let deadline = Instant::now() + timeout;
        loop {
            let (state, changed) = {
                let agents = self.inner.agents.lock().await;
                self.ensure_wall_time(&agents, id)?;
                let agent = agents.get(id).ok_or_else(|| AgentError::NotFound {
                    id: id.as_str().to_string(),
                })?;
                (agent.state, agent.changed.clone())
            };
            if state.is_terminal() {
                return Ok(state);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(AgentError::TimedOut);
            }
            tokio::time::timeout(remaining, changed.notified())
                .await
                .map_err(|_| AgentError::TimedOut)?;
        }
    }

    /// 返回 Agent 当前状态、父子层级和累计资源用量的快照。
    pub async fn snapshot(&self, id: &AgentId) -> Result<AgentControlSnapshot, AgentError> {
        let agents = self.inner.agents.lock().await;
        let agent = agents.get(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        Ok(AgentControlSnapshot {
            id: id.clone(),
            parent: agent.parent.clone(),
            depth: agent.depth,
            state: agent.state,
            tokens_used: agent.tokens_used,
            cost_usd: agent.cost_usd,
        })
    }

    /// 在 Agent 锁内执行受限状态转移，并唤醒所有等待该状态变化的任务。
    async fn transition(
        &self,
        id: &AgentId,
        allowed: &[ControlAgentState],
        next: ControlAgentState,
    ) -> Result<(), AgentError> {
        let mut agents = self.inner.agents.lock().await;
        self.ensure_wall_time(&agents, id)?;
        let agent = agents.get_mut(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if !allowed.contains(&agent.state) {
            return Err(AgentError::InvalidStateTransition {
                from: agent.state,
                to: next,
            });
        }
        agent.state = next;
        agent.changed.notify_waiters();
        Ok(())
    }

    /// 检查 Agent 是否仍在墙钟预算内；所有读写路径都通过此门禁。
    fn ensure_wall_time(
        &self,
        agents: &HashMap<AgentId, ControlAgent>,
        id: &AgentId,
    ) -> Result<(), AgentError> {
        let agent = agents.get(id).ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if agent.started_at.elapsed() > self.inner.budget.max_wall_time {
            return Err(AgentError::TimedOut);
        }
        Ok(())
    }
}

/// 可被取消的状态：尚未开始、运行中或暂停。
fn is_cancellable(state: ControlAgentState) -> bool {
    matches!(
        state,
        ControlAgentState::Registered | ControlAgentState::Running | ControlAgentState::Suspended
    )
}

/// 收集 `root` 及其全部后代的 ID（广度优先，包含 `root` 自身）。
fn subtree_ids(agents: &HashMap<AgentId, ControlAgent>, root: &AgentId) -> Vec<AgentId> {
    let mut result = vec![root.clone()];
    let mut index = 0;
    while index < result.len() {
        let parent = result[index].clone();
        for (id, agent) in agents {
            if agent.parent.as_ref() == Some(&parent) && !result.contains(id) {
                result.push(id.clone());
            }
        }
        index += 1;
    }
    result
}

/// 汇总所有 Agent 的 `(token 数, 费用美元)`。
fn session_totals(agents: &HashMap<AgentId, ControlAgent>) -> (u64, f64) {
    agents
        .values()
        .fold((0u64, 0.0f64), |(tokens, cost), agent| {
            (
                tokens.saturating_add(agent.tokens_used),
                cost + agent.cost_usd,
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AgentCapability;

    fn spec(id: &str) -> AgentSpec {
        AgentSpec {
            id: AgentId::new(id).unwrap(),
            role: "worker".to_string(),
            prompt: "work".to_string(),
            background: true,
            capabilities: vec![AgentCapability::Analysis],
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        }
    }

    fn plane(capacity: usize) -> AgentControlPlane {
        AgentControlPlane::with_capacity(
            AgentBudget {
                max_depth: 1,
                max_concurrent_children: 1,
                max_tokens: 10,
                max_cost_usd: 1.0,
                max_wall_time: Duration::from_secs(5),
            },
            capacity,
            Duration::from_millis(25),
        )
    }

    #[tokio::test]
    async fn lifecycle_rejects_illegal_transitions_and_waits() {
        let plane = plane(1);
        let id = AgentId::new("root").unwrap();
        plane.spawn(None, spec("root"), 1).await.unwrap();
        assert!(plane.resume(&id).await.is_err());
        plane.start(&id).await.unwrap();
        plane.suspend(&id).await.unwrap();
        plane.resume(&id).await.unwrap();
        let waiter = {
            let plane = plane.clone();
            let id = id.clone();
            tokio::spawn(async move { plane.wait(&id, Duration::from_secs(1)).await })
        };
        plane.complete(&id).await.unwrap();
        assert_eq!(waiter.await.unwrap().unwrap(), ControlAgentState::Completed);
        plane.close(&id).await.unwrap();
    }

    #[tokio::test]
    async fn recursion_concurrency_and_usage_budgets_are_enforced() {
        let plane = plane(1);
        let root = AgentId::new("root").unwrap();
        plane.spawn(None, spec("root"), 1).await.unwrap();
        plane.spawn(Some(&root), spec("child"), 1).await.unwrap();
        assert!(plane.spawn(Some(&root), spec("other"), 1).await.is_err());
        assert!(
            plane
                .spawn(Some(&AgentId::new("child").unwrap()), spec("grandchild"), 1)
                .await
                .is_err()
        );
        plane.charge(&root, 10, 1.0).await.unwrap();
        assert!(plane.charge(&root, 1, 0.0).await.is_err());
    }

    #[tokio::test]
    async fn bounded_mailbox_applies_backpressure_and_rejects_duplicates() {
        let plane = plane(1);
        let from = AgentId::new("from").unwrap();
        let to = AgentId::new("to").unwrap();
        plane.spawn(None, spec("from"), 1).await.unwrap();
        plane.spawn(None, spec("to"), 1).await.unwrap();
        let message = ControlMessage {
            id: "m1".to_string(),
            from: from.clone(),
            to: to.clone(),
            content: "one".to_string(),
            message_type: MessageType::TaskAssignment,
        };
        plane.send(message.clone()).await.unwrap();
        assert!(plane.send(message).await.is_err());
        let blocked = plane.send(ControlMessage {
            id: "m2".to_string(),
            from: from.clone(),
            to: to.clone(),
            content: "two".to_string(),
            message_type: MessageType::StatusUpdate,
        });
        assert_eq!(blocked.await.unwrap_err(), AgentError::TimedOut);
        let received = plane
            .recv(&to, Duration::from_secs(1))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received.id, "m1");
    }

    #[tokio::test]
    async fn reopen_allows_only_completed_back_to_running() {
        let plane = plane(1);
        let id = AgentId::new("root").unwrap();
        plane.spawn(None, spec("root"), 1).await.unwrap();
        plane.start(&id).await.unwrap();
        plane.complete(&id).await.unwrap();

        plane.reopen(&id).await.unwrap();
        assert_eq!(
            plane.snapshot(&id).await.unwrap().state,
            ControlAgentState::Running
        );
        // A Running agent must not be reopened again.
        assert!(plane.reopen(&id).await.is_err());
        plane.complete(&id).await.unwrap();
        plane.reopen(&id).await.unwrap();
    }

    #[tokio::test]
    async fn reopen_rejects_cancelled_failed_and_closed_agents() {
        let plane = plane(1);
        let cancelled = AgentId::new("cancelled").unwrap();
        let failed = AgentId::new("failed").unwrap();
        let closed = AgentId::new("closed").unwrap();
        for id in [&cancelled, &failed, &closed] {
            plane.spawn(None, spec(id.as_str()), 1).await.unwrap();
        }
        plane.cancel(&cancelled).await.unwrap();
        plane.start(&failed).await.unwrap();
        plane.fail(&failed, "boom").await.unwrap();
        plane.start(&closed).await.unwrap();
        plane.complete(&closed).await.unwrap();
        plane.close(&closed).await.unwrap();

        for id in [&cancelled, &failed, &closed] {
            match plane.reopen(id).await.unwrap_err() {
                AgentError::InvalidStateTransition { to, .. } => {
                    assert_eq!(to, ControlAgentState::Running);
                }
                other => panic!("expected InvalidStateTransition, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn illegal_transition_returns_invalid_state_transition_variant() {
        // 类型安全验证：非法状态转移返回 InvalidStateTransition 而非 InvalidInput
        let plane = plane(1);
        let id = AgentId::new("root").unwrap();
        plane.spawn(None, spec("root"), 1).await.unwrap();

        // Registered -> Suspended 非法（必须先到 Running）
        let err = plane.suspend(&id).await.unwrap_err();
        match err {
            AgentError::InvalidStateTransition { from, to } => {
                assert_eq!(from, ControlAgentState::Registered);
                assert_eq!(to, ControlAgentState::Suspended);
            }
            other => panic!("期望 InvalidStateTransition，得到 {other:?}"),
        }
    }

    fn deep_plane(session: SessionBudget) -> AgentControlPlane {
        AgentControlPlane::with_session_budget(
            AgentBudget {
                max_depth: 4,
                max_concurrent_children: 4,
                max_tokens: 1_000,
                max_cost_usd: 100.0,
                max_wall_time: Duration::from_secs(5),
            },
            1,
            Duration::from_millis(25),
            session,
        )
    }

    #[tokio::test]
    async fn cancel_cascades_to_all_descendants() {
        let plane = deep_plane(SessionBudget::default());
        let root = AgentId::new("root").unwrap();
        let child = AgentId::new("child").unwrap();
        let grandchild = AgentId::new("grandchild").unwrap();
        let sibling = AgentId::new("sibling").unwrap();
        let unrelated = AgentId::new("unrelated").unwrap();
        plane.spawn(None, spec("root"), 1).await.unwrap();
        plane.spawn(Some(&root), spec("child"), 1).await.unwrap();
        plane
            .spawn(Some(&child), spec("grandchild"), 1)
            .await
            .unwrap();
        plane.spawn(Some(&root), spec("sibling"), 1).await.unwrap();
        plane.spawn(None, spec("unrelated"), 1).await.unwrap();
        plane.start(&child).await.unwrap();
        // A descendant that already finished must be left alone.
        plane.start(&sibling).await.unwrap();
        plane.complete(&sibling).await.unwrap();

        plane.cancel(&root).await.unwrap();

        for id in [&root, &child, &grandchild] {
            assert_eq!(
                plane.snapshot(id).await.unwrap().state,
                ControlAgentState::Cancelled,
                "{} should be cancelled",
                id.as_str()
            );
        }
        assert_eq!(
            plane.snapshot(&sibling).await.unwrap().state,
            ControlAgentState::Completed
        );
        assert_eq!(
            plane.snapshot(&unrelated).await.unwrap().state,
            ControlAgentState::Registered
        );
    }

    #[tokio::test]
    async fn cancel_rejects_terminal_root() {
        let plane = deep_plane(SessionBudget::default());
        let root = AgentId::new("root").unwrap();
        plane.spawn(None, spec("root"), 1).await.unwrap();
        plane.start(&root).await.unwrap();
        plane.complete(&root).await.unwrap();
        assert!(matches!(
            plane.cancel(&root).await,
            Err(AgentError::InvalidStateTransition { .. })
        ));
    }

    #[tokio::test]
    async fn session_budget_unlimited_by_default_does_not_reject() {
        let plane = deep_plane(SessionBudget::default());
        let root = AgentId::new("root").unwrap();
        plane.spawn(None, spec("root"), 1).await.unwrap();
        plane.charge(&root, 900, 50.0).await.unwrap();
        plane.charge(&root, 90, 40.0).await.unwrap();
        assert_eq!(plane.session_usage().await.0, 990);
    }

    #[tokio::test]
    async fn session_token_budget_is_shared_across_agents() {
        let plane = deep_plane(SessionBudget {
            max_tokens: Some(100),
            max_cost_usd: None,
        });
        let a = AgentId::new("a").unwrap();
        let b = AgentId::new("b").unwrap();
        plane.spawn(None, spec("a"), 1).await.unwrap();
        plane.spawn(None, spec("b"), 1).await.unwrap();
        plane.charge(&a, 60, 0.0).await.unwrap();
        plane.charge(&b, 40, 0.0).await.unwrap();
        // Session is now at 100/100; any further spend by either agent is refused
        // and must not be recorded on the agent.
        assert!(plane.charge(&b, 1, 0.0).await.is_err());
        assert!(plane.charge(&a, 1, 0.0).await.is_err());
        let snap = plane.snapshot(&a).await.unwrap();
        assert_eq!(snap.tokens_used, 60);
        assert_eq!(plane.session_usage().await.0, 100);
    }

    #[tokio::test]
    async fn session_cost_budget_is_enforced_and_warns_at_threshold() {
        let plane = deep_plane(SessionBudget {
            max_tokens: None,
            max_cost_usd: Some(10.0),
        });
        let a = AgentId::new("a").unwrap();
        plane.spawn(None, spec("a"), 1).await.unwrap();
        // 8.0 crosses the 80% warn threshold; the charge itself is still allowed.
        plane.charge(&a, 0, 8.0).await.unwrap();
        plane.charge(&a, 0, 2.0).await.unwrap();
        assert!(plane.charge(&a, 0, 0.01).await.is_err());
        assert!((plane.session_usage().await.1 - 10.0).abs() < 1e-9);
    }

    #[test]
    fn warn_threshold_fires_only_on_crossing() {
        assert!(crossed_warn_threshold(7.9, 8.0, 10.0));
        assert!(!crossed_warn_threshold(8.0, 9.0, 10.0));
        assert!(!crossed_warn_threshold(0.0, 7.0, 10.0));
    }

    #[tokio::test]
    async fn budget_exhaustion_returns_budget_exceeded_variant() {
        // 类型安全验证：预算超限返回 BudgetExceeded 而非 ExecutionFailed
        let plane = plane(1);
        let root = AgentId::new("root").unwrap();
        plane.spawn(None, spec("root"), 1).await.unwrap();

        // 耗尽 token 预算（max_tokens=10）
        plane.charge(&root, 10, 0.0).await.unwrap();
        let err = plane.charge(&root, 1, 0.0).await.unwrap_err();
        match err {
            AgentError::BudgetExceeded { tokens, .. } => {
                assert!(tokens >= 10);
            }
            other => panic!("期望 BudgetExceeded，得到 {other:?}"),
        }

        // 耗尽费用预算的 Agent
        let other = AgentId::new("cost").unwrap();
        plane.spawn(None, spec("cost"), 1).await.unwrap();
        plane.charge(&other, 0, 1.0).await.unwrap(); // max_cost_usd=1.0
        let err = plane.charge(&other, 0, 0.01).await.unwrap_err();
        assert!(
            matches!(err, AgentError::BudgetExceeded { .. }),
            "期望 BudgetExceeded，得到 {err:?}"
        );
    }
}
