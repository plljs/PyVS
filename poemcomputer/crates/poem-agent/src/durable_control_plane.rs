use crate::{
    AgentBudget, AgentBudgetReservation, AgentControlSnapshot, AgentError, AgentId,
    AgentOrchestratorSnapshot, AgentSpec, AgentStatus, ControlAgentState, ControlMessage,
    DurableAgentSupervisor, PendingAgentMessageInput, PendingAgentMessageStatus,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc;

#[cfg(test)]
#[path = "agent_worker_control_tests.rs"]
mod worker_control_tests;

#[derive(Debug, Clone)]
pub struct DurableAgentControlPlane {
    supervisor: Arc<DurableAgentSupervisor>,
    budget: AgentBudget,
    mailbox_capacity: usize,
    mailbox_wakes: Arc<MailboxWakeRegistry>,
    receipt_wakes: Arc<ReceiptWakeRegistry>,
    /// 整个会话内**同时存活**（未进入终态）的 agent 总数上限。`None`＝不限制（默认）。
    ///
    /// 与 `AgentBudget::max_concurrent_children`（每个父 agent）互补：深度 4 × 每父 8 理论上能扇出
    /// 很大一棵树，每个后台 agent 是一个 32 MB 栈的 OS 线程，这个字段给整棵树加一个总闸。
    /// 放在这里而不是 `AgentBudget` 里，是因为 `AgentBudget` 在多处以完整结构体字面量构造，
    /// 加字段会让它们全部编译失败。
    max_active_agents: Option<usize>,
}

fn valid_agent_topic(topic: &str) -> bool {
    !topic.is_empty()
        && topic.len() <= 64
        && !topic.starts_with('.')
        && topic.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

/// Independent acknowledgement notifications for receipt observers. This is separate
/// from mailbox wake slots because receipt readers must never replace a worker subscription.
#[derive(Debug, Default)]
struct ReceiptWakeRegistry {
    revision: Mutex<u64>,
    changed: Condvar,
}

impl ReceiptWakeRegistry {
    fn revision(&self) -> u64 {
        *self
            .revision
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn notify(&self) {
        let mut revision = self
            .revision
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *revision = revision.wrapping_add(1);
        self.changed.notify_all();
    }

    fn wait_for_change(&self, observed_revision: u64, timeout: Duration) -> bool {
        let revision = self
            .revision
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *revision != observed_revision {
            return true;
        }
        let (revision, _) = self
            .changed
            .wait_timeout_while(revision, timeout, |revision| *revision == observed_revision)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *revision != observed_revision
    }
}

#[derive(Debug)]
struct MailboxWakeRegistry {
    next_generation: AtomicU64,
    slots: Mutex<BTreeMap<AgentId, MailboxWakeSlot>>,
}

#[derive(Debug)]
struct MailboxWakeSlot {
    generation: u64,
    sender: mpsc::Sender<()>,
}

#[derive(Debug)]
pub struct AgentMailboxSubscription {
    agent_id: AgentId,
    generation: u64,
    receiver: mpsc::Receiver<()>,
    registry: Weak<MailboxWakeRegistry>,
}

impl MailboxWakeRegistry {
    fn new() -> Self {
        Self {
            next_generation: AtomicU64::new(1),
            slots: Mutex::new(BTreeMap::new()),
        }
    }

    fn subscribe(
        self: &Arc<Self>,
        agent_id: &AgentId,
        capacity: usize,
    ) -> AgentMailboxSubscription {
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let (sender, receiver) = mpsc::channel(capacity);
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(agent_id.clone(), MailboxWakeSlot { generation, sender });
        AgentMailboxSubscription {
            agent_id: agent_id.clone(),
            generation,
            receiver,
            registry: Arc::downgrade(self),
        }
    }

    fn notify(&self, agent_id: &AgentId) {
        let slot = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(agent_id)
            .map(|slot| (slot.generation, slot.sender.clone()));
        let Some((generation, sender)) = slot else {
            return;
        };
        match sender.try_send(()) {
            Ok(()) | Err(mpsc::error::TrySendError::Full(())) => {}
            Err(mpsc::error::TrySendError::Closed(())) => {
                let mut slots = self
                    .slots
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if slots
                    .get(agent_id)
                    .is_some_and(|slot| slot.generation == generation)
                {
                    slots.remove(agent_id);
                }
            }
        }
    }

    fn is_current(&self, agent_id: &AgentId, generation: u64) -> bool {
        self.slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(agent_id)
            .is_some_and(|slot| slot.generation == generation)
    }

    fn unsubscribe(&self, agent_id: &AgentId, generation: u64) {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slots
            .get(agent_id)
            .is_some_and(|slot| slot.generation == generation)
        {
            slots.remove(agent_id);
        }
    }
}

impl AgentMailboxSubscription {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_current(&self) -> bool {
        self.registry
            .upgrade()
            .is_some_and(|registry| registry.is_current(&self.agent_id, self.generation))
    }

    pub fn wait_timeout(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if !self.is_current() {
                return false;
            }
            match self.receiver.try_recv() {
                Ok(()) => return true,
                Err(mpsc::error::TryRecvError::Disconnected) => return false,
                Err(mpsc::error::TryRecvError::Empty) => {
                    let now = Instant::now();
                    if now >= deadline {
                        return false;
                    }
                    std::thread::sleep(
                        deadline
                            .saturating_duration_since(now)
                            .min(Duration::from_millis(5)),
                    );
                }
            }
        }
    }
}

impl Drop for AgentMailboxSubscription {
    fn drop(&mut self) {
        if let Some(registry) = self.registry.upgrade() {
            registry.unsubscribe(&self.agent_id, self.generation);
        }
    }
}

/// 对账结果。对账发生在模型请求**已经花掉**token 之后，所以它的职责是如实记账，而不是
/// 事后否决：超出预算只作为标记返回，由调用方决定如何呈现，已完成的成果不能因此丢弃。
/// 上限仍由 `reserve` 在**发起新请求之前**强制：谱系用量一旦超限，后续预留一律失败。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BudgetReconcileOutcome {
    /// 实际用量使谱系的 token/费用总量超过了上限，或这个 agent 已超过墙钟时限。
    pub over_budget: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AgentBudgetAvailability {
    pub remaining_tokens: u64,
    pub remaining_cost_usd: f64,
}

impl DurableAgentControlPlane {
    pub fn with_defaults(supervisor: Arc<DurableAgentSupervisor>) -> Self {
        Self {
            supervisor,
            budget: AgentBudget::default(),
            mailbox_capacity: 64,
            mailbox_wakes: Arc::new(MailboxWakeRegistry::new()),
            receipt_wakes: Arc::new(ReceiptWakeRegistry::default()),
            max_active_agents: None,
        }
    }

    pub fn new(
        supervisor: Arc<DurableAgentSupervisor>,
        budget: AgentBudget,
        mailbox_capacity: usize,
    ) -> Result<Self, AgentError> {
        if mailbox_capacity == 0 {
            return Err(AgentError::InvalidInput {
                reason: "mailbox capacity must be greater than zero".to_string(),
            });
        }
        Ok(Self {
            supervisor,
            budget,
            mailbox_capacity,
            mailbox_wakes: Arc::new(MailboxWakeRegistry::new()),
            receipt_wakes: Arc::new(ReceiptWakeRegistry::default()),
            max_active_agents: None,
        })
    }

    /// 设置会话级同时存活 agent 总数上限；`None` 或 `Some(0)` 都表示不限制
    /// （`0` 当作"不限"而不是"一个都不许"，避免配置写错时把所有子 agent 都封死）。
    pub fn with_max_active_agents(mut self, limit: Option<usize>) -> Self {
        self.max_active_agents = limit.filter(|limit| *limit > 0);
        self
    }

    /// 当前生效的会话级总上限。
    pub fn max_active_agents(&self) -> Option<usize> {
        self.max_active_agents
    }

    pub fn supervisor(&self) -> Arc<DurableAgentSupervisor> {
        self.supervisor.clone()
    }

    /// Durable, invocation-idempotent report from a direct child to its owning main.
    pub fn report_to_main(
        &self,
        sender: &AgentId,
        invocation_id: &str,
        content: &str,
    ) -> Result<String, AgentError> {
        let message_id = format!(
            "main-report:{}",
            blake3::hash(
                &serde_json::to_vec(&(sender.as_str(), invocation_id)).expect("string tuple")
            )
        );
        let report = crate::orchestrator::AgentMainReport {
            message_id: message_id.clone(),
            sender: sender.clone(),
            content: content.into(),
        };
        // Include the payload fingerprint so a changed retry cannot bypass the
        // original-input check via the supervisor's event-id replay shortcut.
        let event = format!("{message_id}:{}", blake3::hash(content.as_bytes()));
        self.supervisor
            .commit(event, "agent_main_report", move |orchestrator| {
                orchestrator.record_main_report(report)
            })?;
        Ok(message_id)
    }

    pub fn subscribe_mailbox(&self, id: &AgentId) -> AgentMailboxSubscription {
        self.mailbox_wakes.subscribe(id, self.mailbox_capacity)
    }

    /// Read the local receipt revision before checking durable state, then wait briefly
    /// for an acknowledgement change. Periodic callers can still detect commits by peers.
    pub fn receipt_revision(&self) -> u64 {
        self.receipt_wakes.revision()
    }

    /// Wait for a local acknowledgement notification without touching worker mailbox slots.
    pub fn wait_for_receipt_change(&self, observed_revision: u64, timeout: Duration) -> bool {
        self.receipt_wakes
            .wait_for_change(observed_revision, timeout)
    }

    /// 返回控制平面唯一预算策略的不可变快照。
    ///
    /// CLI/GUI 运行时必须从此处取得 deadline，避免各自维护与 durable authority 不一致的
    /// 超时常量。
    pub fn budget(&self) -> AgentBudget {
        self.budget.clone()
    }

    pub fn launch(
        &self,
        event_id: impl Into<String>,
        parent: Option<&AgentId>,
        spec: AgentSpec,
    ) -> Result<(), AgentError> {
        let budget = self.budget.clone();
        let max_active_agents = self.max_active_agents;
        let parent = parent.cloned();
        let agent_id = spec.id.clone();
        self.supervisor
            .commit(event_id, "agent_control_launch", move |orchestrator| {
                if orchestrator.get_run(&agent_id).is_some() {
                    return Err(AgentError::InvalidInput {
                        reason: format!("duplicate agent id: {}", agent_id.as_str()),
                    });
                }
                // 会话级总闸：整棵树里仍存活的 agent 数达到上限就拒绝新增。
                if let Some(limit) = max_active_agents {
                    let active = orchestrator
                        .snapshot()
                        .runs
                        .iter()
                        .filter(|run| !run.is_terminal())
                        .count();
                    if active >= limit {
                        return Err(AgentError::ExecutionFailed {
                            reason: "session active agent budget exhausted".to_string(),
                        });
                    }
                }
                let depth = match parent.as_ref() {
                    Some(parent_id) => {
                        let parent_run = orchestrator.get_run(parent_id).ok_or_else(|| {
                            AgentError::NotFound {
                                id: parent_id.as_str().to_string(),
                            }
                        })?;
                        if parent_run.is_terminal() {
                            return Err(AgentError::InvalidInput {
                                reason: "terminal parent cannot spawn children".to_string(),
                            });
                        }
                        let active_children = orchestrator
                            .snapshot()
                            .runs
                            .iter()
                            .filter(|run| {
                                run.control_parent.as_ref() == Some(parent_id) && !run.is_terminal()
                            })
                            .count();
                        if active_children >= budget.max_concurrent_children {
                            return Err(AgentError::ExecutionFailed {
                                reason: "concurrent child budget exhausted".to_string(),
                            });
                        }
                        parent_run.control_depth.saturating_add(1)
                    }
                    // 主会话（无父 Agent）同样受并发预算约束，否则模型可以
                    // 无上限拉起后台子代理（每个都是一个 32MB 栈的 OS 线程）。
                    None => {
                        let active_roots = orchestrator
                            .snapshot()
                            .runs
                            .iter()
                            .filter(|run| run.control_parent.is_none() && !run.is_terminal())
                            .count();
                        if active_roots >= budget.max_concurrent_children {
                            return Err(AgentError::ExecutionFailed {
                                reason: "concurrent root agent budget exhausted".to_string(),
                            });
                        }
                        0
                    }
                };
                if depth > budget.max_depth {
                    return Err(AgentError::ExecutionFailed {
                        reason: "agent recursion depth budget exhausted".to_string(),
                    });
                }
                orchestrator.fork(spec, true)?;
                let run =
                    orchestrator
                        .get_run_mut(&agent_id)
                        .ok_or_else(|| AgentError::NotFound {
                            id: agent_id.as_str().to_string(),
                        })?;
                run.control_parent = parent;
                run.control_depth = depth;
                orchestrator.run(&agent_id, false, budget.max_wall_time)
            })?;
        Ok(())
    }

    pub fn charge(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        tokens: u64,
        cost_usd: f64,
    ) -> Result<(), AgentError> {
        if !cost_usd.is_finite() || cost_usd < 0.0 {
            return Err(AgentError::InvalidInput {
                reason: "cost must be finite and non-negative".to_string(),
            });
        }
        let id = id.clone();
        let budget = self.budget.clone();
        let cost_microusd = (cost_usd * 1_000_000.0).round() as u64;
        self.supervisor
            .commit(event_id, "agent_control_charge", move |orchestrator| {
                let snapshot = orchestrator.snapshot();
                let mut parents = std::collections::BTreeMap::new();
                for candidate in &snapshot.runs {
                    parents.insert(candidate.spec.id.clone(), candidate.control_parent.clone());
                }
                let lineage_root = |candidate: &AgentId| {
                    let mut current = candidate.clone();
                    while let Some(Some(parent)) = parents.get(&current) {
                        current = parent.clone();
                    }
                    current
                };
                let root = lineage_root(&id);
                let lineage_tokens = snapshot
                    .runs
                    .iter()
                    .filter(|candidate| lineage_root(&candidate.spec.id) == root)
                    .fold(0u64, |total, candidate| {
                        total.saturating_add(candidate.control_tokens_used)
                    });
                let lineage_cost = snapshot
                    .runs
                    .iter()
                    .filter(|candidate| lineage_root(&candidate.spec.id) == root)
                    .fold(0u64, |total, candidate| {
                        total.saturating_add(candidate.control_cost_microusd)
                    });
                let run = orchestrator
                    .get_run_mut(&id)
                    .ok_or_else(|| AgentError::NotFound {
                        id: id.as_str().to_string(),
                    })?;
                ensure_wall_time(run.started_at_ms, budget.max_wall_time)?;
                let next_tokens = lineage_tokens.saturating_add(tokens);
                let next_cost = lineage_cost.saturating_add(cost_microusd);
                let max_cost = (budget.max_cost_usd * 1_000_000.0).round() as u64;
                if next_tokens > budget.max_tokens || next_cost > max_cost {
                    return Err(AgentError::ExecutionFailed {
                        reason: "agent token or cost budget exhausted".to_string(),
                    });
                }
                run.control_tokens_used = run.control_tokens_used.saturating_add(tokens);
                run.control_cost_microusd = run.control_cost_microusd.saturating_add(cost_microusd);
                Ok(())
            })?;
        Ok(())
    }

    pub fn availability(&self, id: &AgentId) -> Result<AgentBudgetAvailability, AgentError> {
        let snapshot = self.supervisor.snapshot()?;
        if !snapshot.runs.iter().any(|run| &run.spec.id == id) {
            return Err(AgentError::NotFound {
                id: id.as_str().to_string(),
            });
        }
        let (tokens, cost_microusd) = lineage_budget_totals(&snapshot, id)?;
        let max_cost_microusd = (self.budget.max_cost_usd * 1_000_000.0).round() as u64;
        Ok(AgentBudgetAvailability {
            remaining_tokens: self.budget.max_tokens.saturating_sub(tokens),
            remaining_cost_usd: max_cost_microusd.saturating_sub(cost_microusd) as f64
                / 1_000_000.0,
        })
    }

    pub fn reserve(
        &self,
        event_id: impl Into<String>,
        reservation_id: impl Into<String>,
        id: &AgentId,
        tokens: u64,
        cost_usd: f64,
    ) -> Result<(), AgentError> {
        if !cost_usd.is_finite() || cost_usd < 0.0 {
            return Err(AgentError::InvalidInput {
                reason: "cost must be finite and non-negative".to_string(),
            });
        }
        let id = id.clone();
        let reservation_id = reservation_id.into();
        let budget = self.budget.clone();
        let cost_microusd = (cost_usd * 1_000_000.0).round() as u64;
        self.supervisor.commit(
            event_id,
            "agent_control_budget_reserve",
            move |orchestrator| {
                let snapshot = orchestrator.snapshot();
                let (lineage_tokens, lineage_cost) = lineage_budget_totals(&snapshot, &id)?;
                let max_cost = (budget.max_cost_usd * 1_000_000.0).round() as u64;
                if lineage_tokens.saturating_add(tokens) > budget.max_tokens
                    || lineage_cost.saturating_add(cost_microusd) > max_cost
                {
                    return Err(AgentError::ExecutionFailed {
                        reason: "agent token or cost budget reservation exhausted".to_string(),
                    });
                }
                let run = orchestrator
                    .get_run_mut(&id)
                    .ok_or_else(|| AgentError::NotFound {
                        id: id.as_str().to_string(),
                    })?;
                if run.status != AgentStatus::Running {
                    return Err(AgentError::InvalidInput {
                        reason: "only a running Agent may reserve a new query budget".into(),
                    });
                }
                ensure_wall_time(run.started_at_ms, budget.max_wall_time)?;
                if run
                    .control_budget_reservations
                    .contains_key(&reservation_id)
                {
                    return Err(AgentError::InvalidInput {
                        reason: format!("duplicate agent budget reservation: {reservation_id}"),
                    });
                }
                run.control_budget_reservations.insert(
                    reservation_id,
                    AgentBudgetReservation {
                        tokens,
                        cost_microusd,
                    },
                );
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn reconcile_reservation(
        &self,
        event_id: impl Into<String>,
        reservation_id: impl Into<String>,
        id: &AgentId,
        actual_tokens: u64,
        actual_cost_usd: f64,
    ) -> Result<BudgetReconcileOutcome, AgentError> {
        if !actual_cost_usd.is_finite() || actual_cost_usd < 0.0 {
            return Err(AgentError::InvalidInput {
                reason: "cost must be finite and non-negative".to_string(),
            });
        }
        let id = id.clone();
        let reservation_id = reservation_id.into();
        let budget = self.budget.clone();
        let actual_cost_microusd = (actual_cost_usd * 1_000_000.0).round() as u64;
        let over_budget = std::cell::Cell::new(false);
        let over_budget_ref = &over_budget;
        self.supervisor.commit(
            event_id,
            "agent_control_budget_reconcile",
            move |orchestrator| {
                let snapshot = orchestrator.snapshot();
                let reservation = snapshot
                    .runs
                    .iter()
                    .find(|run| run.spec.id == id)
                    .and_then(|run| run.control_budget_reservations.get(&reservation_id))
                    .cloned()
                    .ok_or_else(|| AgentError::NotFound {
                        id: format!("{}:{reservation_id}", id.as_str()),
                    })?;
                let (lineage_tokens, lineage_cost) = lineage_budget_totals(&snapshot, &id)?;
                let next_tokens = lineage_tokens
                    .saturating_sub(reservation.tokens)
                    .saturating_add(actual_tokens);
                let next_cost = lineage_cost
                    .saturating_sub(reservation.cost_microusd)
                    .saturating_add(actual_cost_microusd);
                let max_cost = (budget.max_cost_usd * 1_000_000.0).round() as u64;
                tracing::debug!(
                    agent_id = %id.as_str(),
                    reservation_id = %reservation_id,
                    reserved_tokens = reservation.tokens,
                    reserved_cost_microusd = reservation.cost_microusd,
                    actual_tokens,
                    actual_cost_microusd,
                    lineage_tokens,
                    lineage_cost_microusd = lineage_cost,
                    next_tokens,
                    next_cost_microusd = next_cost,
                    max_tokens = budget.max_tokens,
                    max_cost_microusd = max_cost,
                    "reconciling agent budget reservation"
                );
                let mut exceeded = next_tokens > budget.max_tokens || next_cost > max_cost;
                let run = orchestrator
                    .get_run_mut(&id)
                    .ok_or_else(|| AgentError::NotFound {
                        id: id.as_str().to_string(),
                    })?;
                exceeded |= ensure_wall_time(run.started_at_ms, budget.max_wall_time).is_err();
                over_budget_ref.set(exceeded);
                run.control_budget_reservations.remove(&reservation_id);
                run.control_tokens_used = run.control_tokens_used.saturating_add(actual_tokens);
                run.control_cost_microusd = run
                    .control_cost_microusd
                    .saturating_add(actual_cost_microusd);
                Ok(())
            },
        )?;
        Ok(BudgetReconcileOutcome {
            over_budget: over_budget.get(),
        })
    }

    pub fn release_reservation(
        &self,
        event_id: impl Into<String>,
        reservation_id: impl Into<String>,
        id: &AgentId,
    ) -> Result<(), AgentError> {
        let id = id.clone();
        let reservation_id = reservation_id.into();
        self.supervisor.commit(
            event_id,
            "agent_control_budget_release",
            move |orchestrator| {
                let run = orchestrator
                    .get_run_mut(&id)
                    .ok_or_else(|| AgentError::NotFound {
                        id: id.as_str().to_string(),
                    })?;
                run.control_budget_reservations.remove(&reservation_id);
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn release_all_reservations(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
    ) -> Result<(), AgentError> {
        let id = id.clone();
        self.supervisor.commit(
            event_id,
            "agent_control_budget_release_all",
            move |orchestrator| {
                let run = orchestrator
                    .get_run_mut(&id)
                    .ok_or_else(|| AgentError::NotFound {
                        id: id.as_str().to_string(),
                    })?;
                run.control_budget_reservations.clear();
                Ok(())
            },
        )?;
        Ok(())
    }

    pub fn start(&self, event_id: impl Into<String>, id: &AgentId) -> Result<(), AgentError> {
        let id = id.clone();
        let max_wall_time = self.budget.max_wall_time;
        self.supervisor
            .commit(event_id, "agent_control_start", move |orchestrator| {
                orchestrator.run(&id, false, max_wall_time)
            })?;
        Ok(())
    }

    /// Suspend only this Agent's execution, preserving its nonterminal record,
    /// original wall-time origin, budgets, messages and descendants.
    pub fn interrupt_worker(
        &self,
        event_id: impl Into<String>,
        caller: Option<&AgentId>,
        id: &AgentId,
    ) -> Result<crate::SupervisorCommit, AgentError> {
        self.change_worker_suspension(event_id.into(), caller, id, true)
    }

    /// Resume a suspended execution without resetting its original wall-time budget.
    /// The host must first own this Agent's worker lifecycle lock.
    pub fn resume_worker(
        &self,
        event_id: impl Into<String>,
        caller: Option<&AgentId>,
        id: &AgentId,
    ) -> Result<crate::SupervisorCommit, AgentError> {
        self.change_worker_suspension(event_id.into(), caller, id, false)
    }

    fn change_worker_suspension(
        &self,
        event_id: String,
        caller: Option<&AgentId>,
        id: &AgentId,
        suspended: bool,
    ) -> Result<crate::SupervisorCommit, AgentError> {
        let kind = if suspended {
            "agent_control_interrupt_worker"
        } else {
            "agent_control_resume_worker"
        };
        let authorize = |snapshot: &crate::AgentOrchestratorSnapshot| {
            if caller.is_some_and(|caller| {
                !snapshot
                    .runs
                    .iter()
                    .any(|run| run.spec.id == *caller && !run.is_terminal())
            }) || !descendants_of(snapshot, caller)
                .iter()
                .any(|item| item.id == *id)
            {
                return Err(AgentError::InvalidInput {
                    reason: "worker target is outside the active caller's Agent subtree".into(),
                });
            }
            Ok(())
        };
        // Duplicate commits skip their closure. Recheck current authority before
        // replay too; a receipt from an earlier caller lifetime grants no access.
        authorize(&self.supervisor.snapshot()?)?;
        let commit = self.supervisor.commit(event_id, kind, |orchestrator| {
            authorize(&orchestrator.snapshot())?;
            let run = orchestrator
                .get_run_mut(id)
                .ok_or_else(|| AgentError::NotFound {
                    id: id.as_str().into(),
                })?;
            if suspended {
                if run.status == AgentStatus::Running {
                    run.status = AgentStatus::WaitingForMessage;
                }
            } else {
                match run.status {
                    AgentStatus::WaitingForMessage => {
                        ensure_wall_time(run.started_at_ms, self.budget.max_wall_time)?;
                        run.status = AgentStatus::Running;
                    }
                    AgentStatus::Running => {}
                    _ => {
                        return Err(AgentError::InvalidInput {
                            reason: "only a suspended or running Agent can resume".into(),
                        });
                    }
                }
            }
            Ok(())
        })?;
        self.mailbox_wakes.notify(id);
        self.receipt_wakes.notify();
        Ok(commit)
    }

    pub fn queue_message(
        &self,
        event_id: impl Into<String>,
        message: ControlMessage,
    ) -> Result<(), AgentError> {
        let wake_agent_id = message.to.clone();
        let capacity = self.mailbox_capacity;
        self.supervisor
            .commit(event_id, "agent_control_message", move |orchestrator| {
                let recipient =
                    orchestrator
                        .get_run(&message.to)
                        .ok_or_else(|| AgentError::NotFound {
                            id: message.to.as_str().to_string(),
                        })?;
                if recipient.is_terminal() {
                    return Err(AgentError::InvalidInput {
                        reason: "cannot send to terminal agent".to_string(),
                    });
                }
                if recipient.control_message_ids.contains(&message.id) {
                    return Err(AgentError::InvalidInput {
                        reason: format!("duplicate message id: {}", message.id),
                    });
                }
                if recipient
                    .pending_message_history
                    .iter()
                    .filter(|record| record.acked_at_ms.is_none())
                    .count()
                    >= capacity
                {
                    return Err(AgentError::TimedOut);
                }
                orchestrator.send_message(
                    &message.from,
                    &message.to,
                    message.content.clone(),
                    message.message_type.clone(),
                )?;
                orchestrator.queue_pending_message_with_id(
                    &message.to,
                    message.id.clone(),
                    message.content,
                )?;
                orchestrator
                    .get_run_mut(&message.to)
                    .ok_or_else(|| AgentError::NotFound {
                        id: message.to.as_str().to_string(),
                    })?
                    .control_message_ids
                    .insert(message.id);
                Ok(())
            })?;
        self.mailbox_wakes.notify(&wake_agent_id);
        Ok(())
    }

    pub fn queue_pending(
        &self,
        event_id: impl Into<String>,
        message_id: impl Into<String>,
        to: &AgentId,
        content: impl Into<String>,
    ) -> Result<(), AgentError> {
        let message_id = message_id.into();
        let to = to.clone();
        let wake_agent_id = to.clone();
        let content = content.into();
        let capacity = self.mailbox_capacity;
        self.supervisor
            .commit(event_id, "agent_control_pending", move |orchestrator| {
                let recipient = orchestrator
                    .get_run(&to)
                    .ok_or_else(|| AgentError::NotFound {
                        id: to.as_str().to_string(),
                    })?;
                if recipient.is_terminal() {
                    return Err(AgentError::InvalidInput {
                        reason: "cannot send to terminal agent".to_string(),
                    });
                }
                if recipient.control_message_ids.contains(&message_id) {
                    return Err(AgentError::InvalidInput {
                        reason: format!("duplicate message id: {message_id}"),
                    });
                }
                if recipient
                    .pending_message_history
                    .iter()
                    .filter(|record| record.acked_at_ms.is_none())
                    .count()
                    >= capacity
                {
                    return Err(AgentError::TimedOut);
                }
                orchestrator.queue_pending_message_with_id(&to, message_id.clone(), content)?;
                orchestrator
                    .get_run_mut(&to)
                    .ok_or_else(|| AgentError::NotFound {
                        id: to.as_str().to_string(),
                    })?
                    .control_message_ids
                    .insert(message_id);
                Ok(())
            })?;
        self.mailbox_wakes.notify(&wake_agent_id);
        Ok(())
    }

    /// Atomically enqueue one message to a bounded set of active Agents.
    /// The caller supplies stable per-recipient message IDs so each receipt remains
    /// independently observable through `pending_message_status`.
    pub fn queue_pending_batch(
        &self,
        event_id: impl Into<String>,
        messages: Vec<PendingAgentMessageInput>,
    ) -> Result<(), AgentError> {
        self.queue_pending_batch_scoped(event_id, messages, None, None, None)
    }

    /// One logical subtree broadcast. Recipients are selected under the journal
    /// lock, and retries recover the first acceptance rather than today's tree.
    /// The event ID must identify the caller's invocation independently of input.
    pub fn queue_subtree_message(
        &self,
        event_id: impl Into<String>,
        sender: Option<&AgentId>,
        content: impl Into<String>,
    ) -> Result<Vec<PendingAgentMessageInput>, AgentError> {
        let event_id = event_id.into();
        let content = content.into();
        let sender = sender.cloned();
        if content.trim().is_empty() || content.len() > 32_768 {
            return Err(AgentError::InvalidInput {
                reason: "message must contain 1..=32768 UTF-8 bytes".into(),
            });
        }
        let authorize = |orchestrator: &crate::AgentOrchestrator| -> Result<(), AgentError> {
            if let Some(sender) = &sender {
                let run = orchestrator
                    .get_run(sender)
                    .ok_or_else(|| AgentError::NotFound {
                        id: sender.as_str().into(),
                    })?;
                if run.is_terminal() {
                    return Err(AgentError::InvalidInput {
                        reason: "terminal Agent cannot broadcast to its subtree".into(),
                    });
                }
            }
            Ok(())
        };
        authorize(&crate::AgentOrchestrator::from_snapshot(
            self.supervisor.snapshot()?,
        )?)?;
        let mut fingerprint = blake3::Hasher::new();
        fingerprint.update(b"poem.subtree-message-input.v2\0");
        fingerprint.update(&[u8::from(sender.is_some())]);
        for part in [
            sender.as_ref().map_or("main", AgentId::as_str),
            content.as_str(),
        ] {
            fingerprint.update(&(part.len() as u64).to_le_bytes());
            fingerprint.update(part.as_bytes());
        }
        let kind = format!(
            "agent_control_subtree_fanout:{}",
            fingerprint.finalize().to_hex()
        );
        let commit = self
            .supervisor
            .commit(event_id.clone(), kind.clone(), |orchestrator| {
                authorize(orchestrator)?;
                let snapshot = orchestrator.snapshot();
                let visible = match &sender {
                    Some(sender) => descendants_of(&snapshot, Some(sender))
                        .into_iter()
                        .map(|agent| agent.id)
                        .collect::<std::collections::BTreeSet<_>>(),
                    None => snapshot
                        .runs
                        .iter()
                        .map(|run| run.spec.id.clone())
                        .collect(),
                };
                let messages = visible
                    .into_iter()
                    .filter(|id| {
                        orchestrator
                            .get_run(id)
                            .is_some_and(|run| !run.is_terminal())
                    })
                    .map(|to| PendingAgentMessageInput {
                        message_id: subtree_message_id(&event_id, &to),
                        to,
                        content: content.clone(),
                    })
                    .collect::<Vec<_>>();
                if messages.is_empty() || messages.len() > 32 {
                    return Err(AgentError::InvalidInput {
                        reason: "subtree broadcast requires 1..=32 active recipients".into(),
                    });
                }
                enqueue_pending_messages(orchestrator, messages, self.mailbox_capacity)
            })?;
        let (accepted_kind, accepted) = self
            .supervisor
            .committed_event_state(&event_id)?
            .ok_or_else(|| AgentError::InvalidInput {
                reason: "broadcast has no durable acceptance".into(),
            })?;
        if accepted_kind != kind {
            return Err(AgentError::InvalidInput {
                reason: "broadcast invocation ID was already used with different input".into(),
            });
        }
        let mut messages = Vec::new();
        for run in accepted.runs {
            let message_id = subtree_message_id(&event_id, &run.spec.id);
            if let Some(record) = run
                .pending_message_history
                .iter()
                .find(|record| record.message_id == message_id)
            {
                if record.content != content || !run.control_message_ids.contains(&message_id) {
                    return Err(AgentError::InvalidInput {
                        reason: "inconsistent durable broadcast acceptance".into(),
                    });
                }
                messages.push(PendingAgentMessageInput {
                    message_id,
                    to: run.spec.id,
                    content: record.content.clone(),
                });
            }
        }
        messages.sort_by(|a, b| a.to.cmp(&b.to));
        if messages.is_empty() || messages.len() > 32 {
            return Err(AgentError::InvalidInput {
                reason: "broadcast acceptance has no valid recipient set".into(),
            });
        }
        if !commit.duplicate {
            for message in &messages {
                self.mailbox_wakes.notify(&message.to);
            }
        }
        Ok(messages)
    }

    /// Durable topic fan-out. The sender and every recipient must still be subscribed
    /// when the single batch commit runs, so revocation cannot race a publish.
    pub fn queue_topic_batch(
        &self,
        event_id: impl Into<String>,
        topic: impl Into<String>,
        sender: Option<&AgentId>,
        messages: Vec<PendingAgentMessageInput>,
    ) -> Result<(), AgentError> {
        let topic = topic.into();
        if !valid_agent_topic(&topic) {
            return Err(AgentError::InvalidInput {
                reason: "invalid Agent channel topic".into(),
            });
        }
        self.queue_pending_batch_scoped(
            event_id,
            messages,
            Some((topic, sender.cloned())),
            None,
            None,
        )
    }

    /// Publish an Agent-authored channel post and retain an outgoing copy in the
    /// same transaction as fan-out. A lone publisher can report to its parent
    /// without inventing a recipient, mailbox lease or acknowledgement.
    pub fn queue_topic_post(
        &self,
        event_id: impl Into<String>,
        topic: impl Into<String>,
        sender: &AgentId,
        post_id: &str,
        content: impl Into<String>,
        messages: Vec<PendingAgentMessageInput>,
    ) -> Result<(), AgentError> {
        self.publish_topic_post(event_id, topic, Some(sender), post_id, content, messages)
    }

    /// Retain the canonical channel post and its original delivery acceptance in
    /// the same commit as mailbox fan-out and any Agent publisher's outgoing copy.
    pub fn publish_topic_post(
        &self,
        event_id: impl Into<String>,
        topic: impl Into<String>,
        sender: Option<&AgentId>,
        post_id: &str,
        content: impl Into<String>,
        messages: Vec<PendingAgentMessageInput>,
    ) -> Result<(), AgentError> {
        self.publish_topic_post_internal(event_id, topic, sender, post_id, content, messages, false)
    }

    /// Model-facing publish: abort if membership/notification changes made the
    /// caller's complete recipient selection stale before the atomic commit.
    pub fn publish_subscribed_topic_post(
        &self,
        event_id: impl Into<String>,
        topic: impl Into<String>,
        sender: Option<&AgentId>,
        post_id: &str,
        content: impl Into<String>,
        messages: Vec<PendingAgentMessageInput>,
    ) -> Result<(), AgentError> {
        self.publish_topic_post_internal(event_id, topic, sender, post_id, content, messages, true)
    }

    fn publish_topic_post_internal(
        &self,
        event_id: impl Into<String>,
        topic: impl Into<String>,
        sender: Option<&AgentId>,
        post_id: &str,
        content: impl Into<String>,
        messages: Vec<PendingAgentMessageInput>,
        complete_selection: bool,
    ) -> Result<(), AgentError> {
        let topic = topic.into();
        let content = content.into();
        if !crate::orchestrator::valid_registered_channel(&topic)
            || post_id.len() != 64
            || !post_id.bytes().all(|byte| byte.is_ascii_hexdigit())
            || content.trim().is_empty()
            || messages.iter().any(|message| message.content != content)
        {
            return Err(AgentError::InvalidInput {
                reason: "invalid retained Agent channel post".into(),
            });
        }
        self.queue_pending_batch_scoped(
            event_id,
            messages,
            Some((topic, sender.cloned())),
            sender.map(|sender| {
                (
                    sender.clone(),
                    format!("agent-channel:{post_id}:outbox"),
                    content.clone(),
                )
            }),
            Some((post_id.to_string(), content, complete_selection)),
        )
    }

    /// Store one channel post without changing subscriptions, mailbox state,
    /// delivery receipts, lifecycle events or worker wake slots.
    pub fn append_topic_post(
        &self,
        event_id: impl Into<String>,
        topic: impl Into<String>,
        sender: Option<&AgentId>,
        post_id: &str,
        content: impl Into<String>,
    ) -> Result<(), AgentError> {
        let topic = topic.into();
        let sender = sender.cloned();
        let post_id = post_id.to_string();
        let content = content.into();
        if !valid_agent_topic(&topic)
            || !topic.starts_with("channel-")
            || post_id.len() != 64
            || !post_id.bytes().all(|byte| byte.is_ascii_hexdigit())
            || content.trim().is_empty()
        {
            return Err(AgentError::InvalidInput {
                reason: "invalid silent channel post".into(),
            });
        }
        self.supervisor.commit(
            event_id,
            "agent_control_channel_append",
            move |orchestrator| {
                if let Some(sender) = &sender {
                    let run = orchestrator
                        .get_run(sender)
                        .ok_or_else(|| AgentError::NotFound {
                            id: sender.as_str().into(),
                        })?;
                    if run.is_terminal() || !run.spec.subscriptions.contains(&topic) {
                        return Err(AgentError::InvalidInput {
                            reason: "channel publisher is not an active member".into(),
                        });
                    }
                }
                let member_ids = orchestrator.channel_member_ids(&topic);
                if member_ids.is_empty() && !orchestrator.channel_is_registered(&topic) {
                    return Err(AgentError::InvalidInput {
                        reason: "silent channel post requires an existing channel".into(),
                    });
                }
                if orchestrator
                    .channel_archive_posts()
                    .iter()
                    .any(|post| post.post_id == post_id)
                {
                    return Err(AgentError::InvalidInput {
                        reason: "duplicate archived channel post id".into(),
                    });
                }
                let created_at_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| AgentError::InvalidInput {
                        reason: "channel post clock is before UNIX epoch".into(),
                    })?
                    .as_millis() as u64;
                orchestrator.retain_channel_archive_post(crate::AgentChannelArchivePost {
                    post_id,
                    topic,
                    sender,
                    content,
                    member_ids,
                    created_at_ms,
                    delivery: None,
                    legacy_source_sequence: None,
                })?;
                Ok(())
            },
        )?;
        Ok(())
    }

    fn queue_pending_batch_scoped(
        &self,
        event_id: impl Into<String>,
        messages: Vec<PendingAgentMessageInput>,
        topic: Option<(String, Option<AgentId>)>,
        outgoing: Option<(AgentId, String, String)>,
        archive: Option<(String, String, bool)>,
    ) -> Result<(), AgentError> {
        const MAX_FANOUT_RECIPIENTS: usize = 32;
        if (messages.is_empty() && outgoing.is_none() && archive.is_none())
            || messages.len() > MAX_FANOUT_RECIPIENTS
        {
            return Err(AgentError::InvalidInput {
                reason: format!(
                    "Agent message fan-out must contain 1..={MAX_FANOUT_RECIPIENTS} recipients"
                ),
            });
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut recipients = std::collections::BTreeSet::new();
        for message in &messages {
            if message.message_id.trim().is_empty()
                || message.content.trim().is_empty()
                || !ids.insert(message.message_id.clone())
                || !recipients.insert(message.to.clone())
            {
                return Err(AgentError::InvalidInput {
                    reason: "Agent message fan-out contains an empty field or duplicate recipient/message id".to_string(),
                });
            }
        }
        let capacity = self.mailbox_capacity;
        let selected_recipients = recipients.clone();
        let commit = self.supervisor.commit(event_id, "agent_control_pending_batch", move |orchestrator| {
            let thread_root = if let (Some((topic,_)),Some((_,content,_))) = (&topic,&archive) {
                match crate::orchestrator::channel_parent(topic,content) {
                    Some(Some(parent)) => Some(orchestrator.channel_thread_root(topic,&parent)?),
                    Some(None) => None,
                    None => return Err(AgentError::InvalidInput {reason:"invalid channel post envelope".into()}),
                }
            } else {None};
            if let Some((topic, sender)) = &topic {
                if let Some(sender) = sender {
                    let run = orchestrator.get_run(sender).ok_or_else(|| AgentError::NotFound { id: sender.as_str().to_string() })?;
                    if run.is_terminal() || !run.spec.subscriptions.iter().any(|sub| sub == topic) {
                        return Err(AgentError::InvalidInput { reason: "channel publisher is not an active member".into() });
                    }
                }
                if archive.is_some() && sender.is_none() && !orchestrator.snapshot().runs.iter()
                    .any(|run|!run.is_terminal() && run.spec.subscriptions.contains(topic)) {
                    return Err(AgentError::InvalidInput {reason:"channel has no active members".into()});
                }
                if archive.as_ref().is_some_and(|(_,_,complete)|*complete) {
                    let expected=orchestrator.snapshot().runs.iter().filter(|run|!run.is_terminal()
                        && sender.as_ref()!=Some(&run.spec.id) && run.spec.subscriptions.contains(topic)
                        && orchestrator.channel_notification_enabled(topic,&run.spec.id,thread_root.as_deref()))
                        .map(|run|run.spec.id.clone()).collect::<std::collections::BTreeSet<_>>();
                    if expected!=selected_recipients {
                        return Err(AgentError::InvalidInput {reason:"channel subscriptions changed before publish; retry with the current subscriber selection".into()});
                    }
                }
            }
            for message in &messages {
                let recipient = orchestrator.get_run(&message.to).ok_or_else(|| AgentError::NotFound {
                    id: message.to.as_str().to_string(),
                })?;
                if let Some((topic, sender)) = &topic {
                    if sender.as_ref() == Some(&message.to)
                        || !recipient.spec.subscriptions.iter().any(|sub| sub == topic)
                    {
                        return Err(AgentError::InvalidInput { reason: "channel recipient is no longer an active member".into() });
                    }
                    if archive.is_some() && !orchestrator.channel_notification_enabled(topic,&message.to,thread_root.as_deref()) {
                        return Err(AgentError::InvalidInput {reason:"channel recipient no longer subscribes to these notifications".into()});
                    }
                }
            }
            if let Some((post_id, content, _)) = archive {
                let (topic, sender) = topic.as_ref().ok_or_else(|| AgentError::InvalidInput { reason: "archived post requires a channel".into() })?;
                if orchestrator.channel_archive_posts().iter().any(|post| post.post_id == post_id) {
                    return Err(AgentError::InvalidInput { reason: "duplicate archived channel post id".into() });
                }
                let created_at_ms = SystemTime::now().duration_since(UNIX_EPOCH)
                    .map_err(|_| AgentError::InvalidInput { reason: "channel post clock is before UNIX epoch".into() })?.as_millis() as u64;
                orchestrator.retain_channel_archive_post(crate::AgentChannelArchivePost {
                    post_id, topic: topic.clone(), sender: sender.clone(), content,
                    member_ids: orchestrator.channel_member_ids(topic), created_at_ms,
                    legacy_source_sequence:None, delivery: Some(crate::AgentChannelPostDelivery {
                        recipients: messages.iter().map(|message| (message.to.clone(), message.message_id.clone())).collect(),
                        retained_outgoing_copy: outgoing.is_some(),
                    }),
                })?;
            }
            enqueue_pending_messages(orchestrator, messages, capacity)?;
            if let Some((sender,message_id,content))=outgoing {
                let channel=topic.as_ref().ok_or_else(||AgentError::InvalidInput {reason:"retained post requires a channel".into()})?.0.clone();
                let run=orchestrator.get_run_mut(&sender).ok_or_else(||AgentError::NotFound {id:sender.as_str().to_string()})?;
                if run.outbox.iter().any(|message|matches!(&message.message_type,crate::MessageType::Custom(id) if id==&message_id)) {
                    return Err(AgentError::InvalidInput {reason:"duplicate retained channel post id".into()});
                }
                run.outbox.push(crate::AgentMessage {
                    from:sender, to:AgentId::new(channel)?, content,
                    message_type:crate::MessageType::Custom(message_id),
                    timestamp_ms:std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_|AgentError::InvalidInput {reason:"channel post clock is before UNIX epoch".into()})?.as_millis() as u64,
                });
            }
            Ok(())
        })?;
        if !commit.duplicate {
            for recipient in recipients {
                self.mailbox_wakes.notify(&recipient);
            }
        }
        Ok(())
    }

    /// Replace root-post/individual-thread notification choices without changing
    /// membership. None explicitly restores legacy all-post notifications.
    pub fn set_topic_subscriptions(
        &self,
        event_id: impl Into<String>,
        caller: Option<&AgentId>,
        id: &AgentId,
        topic: &str,
        settings: Option<crate::AgentChannelSubscriptions>,
    ) -> Result<Option<crate::AgentChannelSubscriptions>, AgentError> {
        if !crate::orchestrator::valid_registered_channel(topic) {
            return Err(AgentError::InvalidInput {
                reason: "invalid channel id".into(),
            });
        }
        let authorize = |snapshot: &AgentOrchestratorSnapshot| -> Result<(), AgentError> {
            if let Some(caller) = caller {
                if !snapshot
                    .runs
                    .iter()
                    .any(|run| &run.spec.id == caller && !run.is_terminal())
                    || (caller != id
                        && !descendants_of(snapshot, Some(caller))
                            .iter()
                            .any(|agent| &agent.id == id))
                {
                    return Err(AgentError::InvalidInput {
                        reason: "notification target is outside the active caller's subtree".into(),
                    });
                }
            }
            if !snapshot.runs.iter().any(|run| {
                &run.spec.id == id
                    && !run.is_terminal()
                    && run.spec.subscriptions.iter().any(|sub| sub == topic)
            }) {
                return Err(AgentError::InvalidInput {
                    reason: "notification target must be an active channel member".into(),
                });
            }
            Ok(())
        };
        authorize(&self.supervisor.snapshot()?)?;
        let input = serde_json::to_vec(&(caller, id, topic, &settings)).map_err(|error| {
            AgentError::InvalidInput {
                reason: error.to_string(),
            }
        })?;
        let kind = format!(
            "agent_control_channel_notifications:{}",
            blake3::hash(&input).to_hex()
        );
        let event_id = event_id.into();
        self.supervisor
            .commit(event_id.clone(), kind.clone(), |orchestrator| {
                authorize(&orchestrator.snapshot())?;
                orchestrator.set_channel_subscriptions(topic, id.clone(), settings)
            })?;
        let (accepted_kind, accepted) = self
            .supervisor
            .committed_event_state(&event_id)?
            .ok_or_else(|| AgentError::InvalidInput {
                reason: "notification settings have no durable acceptance".into(),
            })?;
        if accepted_kind != kind {
            return Err(AgentError::InvalidInput {
                reason: "notification settings invocation ID was already used with different input"
                    .into(),
            });
        }
        Ok(accepted
            .channel_registry
            .get(topic)
            .and_then(|metadata| metadata.notification_subscriptions.get(id))
            .cloned())
    }

    /// Persist a topic subscription in the Agent's existing durable AgentSpec.
    /// Returns true only when the membership changed.
    pub fn subscribe_topic(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        topic: impl Into<String>,
    ) -> Result<bool, AgentError> {
        let id = id.clone();
        let topic = topic.into();
        if !valid_agent_topic(&topic) {
            return Err(AgentError::InvalidInput {
                reason: "invalid Agent channel topic".into(),
            });
        }
        let (_, changed) = self.supervisor.transact(
            event_id,
            "agent_control_topic_subscribe",
            move |orchestrator| {
                let run = orchestrator
                    .get_run_mut(&id)
                    .ok_or_else(|| AgentError::NotFound {
                        id: id.as_str().to_string(),
                    })?;
                if run.is_terminal() {
                    return Err(AgentError::InvalidInput {
                        reason: "terminal Agent cannot subscribe to a channel".into(),
                    });
                }
                let changed = !run.spec.subscriptions.iter().any(|sub| sub == &topic);
                if changed {
                    run.spec.subscriptions.push(topic.clone());
                    run.spec.subscriptions.sort();
                }
                if topic.starts_with("channel-") {
                    orchestrator.record_channel_members(&topic, std::iter::once(id).collect())?;
                }
                Ok(changed)
            },
        )?;
        Ok(changed)
    }

    /// Atomically add one topic membership to a bounded set of active Agents.
    pub fn subscribe_topic_batch(
        &self,
        event_id: impl Into<String>,
        agents: Vec<AgentId>,
        topic: impl Into<String>,
    ) -> Result<(), AgentError> {
        self.subscribe_topic_batch_internal(event_id, agents, topic.into(), false, None)
    }

    /// Register a channel even when the main conversation has no Agent members.
    /// Registration and any initial subscriptions commit atomically.
    pub fn create_topic(
        &self,
        event_id: impl Into<String>,
        agents: Vec<AgentId>,
        topic: impl Into<String>,
    ) -> Result<(), AgentError> {
        self.create_topic_as(event_id, agents, topic, None)
    }

    pub fn create_topic_as(
        &self,
        event_id: impl Into<String>,
        agents: Vec<AgentId>,
        topic: impl Into<String>,
        creator: Option<&AgentId>,
    ) -> Result<(), AgentError> {
        let topic = topic.into();
        if !topic.starts_with("channel-")
            || creator.is_some_and(|creator| !agents.contains(creator))
        {
            return Err(AgentError::InvalidInput {
                reason: "invalid channel id".into(),
            });
        }
        self.subscribe_topic_batch_internal(event_id, agents, topic, true, Some(creator.cloned()))
    }

    fn subscribe_topic_batch_internal(
        &self,
        event_id: impl Into<String>,
        agents: Vec<AgentId>,
        topic: String,
        allow_empty: bool,
        creation: Option<Option<AgentId>>,
    ) -> Result<(), AgentError> {
        const MAX_MEMBERS: usize = 33;
        if !valid_agent_topic(&topic)
            || (!allow_empty && agents.is_empty())
            || agents.len() > MAX_MEMBERS
        {
            return Err(AgentError::InvalidInput {
                reason: format!(
                    "channel membership must contain 1..={MAX_MEMBERS} Agents and a valid topic"
                ),
            });
        }
        let unique = agents
            .iter()
            .cloned()
            .collect::<std::collections::BTreeSet<_>>();
        if unique.len() != agents.len() {
            return Err(AgentError::InvalidInput {
                reason: "channel membership contains duplicate Agents".into(),
            });
        }
        self.supervisor.commit(
            event_id,
            "agent_control_topic_subscribe_batch",
            move |orchestrator| {
                for id in &agents {
                    let run = orchestrator
                        .get_run(id)
                        .ok_or_else(|| AgentError::NotFound {
                            id: id.as_str().to_string(),
                        })?;
                    if run.is_terminal() {
                        return Err(AgentError::InvalidInput {
                            reason: "terminal Agent cannot join a channel".into(),
                        });
                    }
                }
                if topic.starts_with("channel-") {
                    let existed = orchestrator.channel_is_registered(&topic)
                        || !orchestrator.channel_member_ids(&topic).is_empty();
                    orchestrator
                        .record_channel_members(&topic, agents.iter().cloned().collect())?;
                    if !existed {
                        if let Some(creator) = creation {
                            orchestrator.initialize_channel_creation(&topic, creator)?;
                        }
                    }
                }
                for id in agents {
                    let run =
                        orchestrator
                            .get_run_mut(&id)
                            .ok_or_else(|| AgentError::NotFound {
                                id: id.as_str().to_string(),
                            })?;
                    if !run.spec.subscriptions.iter().any(|sub| sub == &topic) {
                        run.spec.subscriptions.push(topic.clone());
                        run.spec.subscriptions.sort();
                    }
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Create a main-owned empty channel or replace an existing description only.
    /// Logical retry identity is caller supplied; input conflicts are checked
    /// against the original committed event, even after later description edits.
    pub fn upsert_topic_description(
        &self,
        event_id: impl Into<String>,
        topic: impl Into<String>,
        sender: Option<&AgentId>,
        description: impl Into<String>,
    ) -> Result<crate::AgentChannelMetadata, AgentError> {
        let event_id = event_id.into();
        let topic = topic.into();
        let description = description.into();
        if !crate::orchestrator::valid_registered_channel(&topic) || description.len() > 512 {
            return Err(AgentError::InvalidInput {
                reason: "invalid channel or description (maximum 512 UTF-8 bytes)".into(),
            });
        }
        let sender = sender.cloned();
        let authorize = |orchestrator: &crate::AgentOrchestrator| -> Result<(), AgentError> {
            if let Some(sender) = &sender {
                let run = orchestrator
                    .get_run(sender)
                    .ok_or_else(|| AgentError::NotFound {
                        id: sender.as_str().to_string(),
                    })?;
                if run.is_terminal() || !run.spec.subscriptions.contains(&topic) {
                    return Err(AgentError::InvalidInput {
                        reason: "only an active channel member can edit its description".into(),
                    });
                }
            }
            Ok(())
        };
        // Also enforce current authorization on successful request replays.
        let current = crate::AgentOrchestrator::from_snapshot(self.supervisor.snapshot()?)?;
        authorize(&current)?;
        let mut hash = blake3::Hasher::new();
        hash.update(b"poem.channel-description.v1\0");
        hash.update(&[u8::from(sender.is_some())]);
        for part in [
            sender.as_ref().map_or("main", AgentId::as_str),
            topic.as_str(),
            description.as_str(),
        ] {
            hash.update(&(part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        let kind = format!("agent_control_channel_upsert:{}", hash.finalize().to_hex());
        self.supervisor
            .commit(event_id.clone(), kind.clone(), |orchestrator| {
                authorize(orchestrator)?;
                let members = orchestrator.channel_member_ids(&topic);
                let existed = orchestrator.channel_is_registered(&topic) || !members.is_empty();
                orchestrator.record_channel_members(&topic, members)?;
                if !existed {
                    orchestrator.initialize_channel_creation(&topic, None)?;
                }
                orchestrator.set_channel_description(&topic, description)
            })?;
        let (accepted_kind, accepted) = self
            .supervisor
            .committed_event_state(&event_id)?
            .ok_or_else(|| AgentError::InvalidInput {
                reason: "description update has no durable acceptance".into(),
            })?;
        if accepted_kind != kind {
            return Err(AgentError::InvalidInput {
                reason: "channel update invocation ID was already used with different input".into(),
            });
        }
        let accepted = crate::AgentOrchestrator::from_snapshot(accepted)?.snapshot();
        accepted
            .channel_registry
            .get(&topic)
            .cloned()
            .ok_or_else(|| AgentError::InvalidInput {
                reason: "description update has no channel metadata".into(),
            })
    }

    /// Persist removal of a topic subscription. Queued messages remain intact.
    pub fn unsubscribe_topic(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        topic: &str,
    ) -> Result<bool, AgentError> {
        let id = id.clone();
        let topic = topic.to_string();
        if !valid_agent_topic(&topic) {
            return Err(AgentError::InvalidInput {
                reason: "invalid Agent channel topic".into(),
            });
        }
        let (_, changed) = self.supervisor.transact(
            event_id,
            "agent_control_topic_unsubscribe",
            move |orchestrator| {
                if topic.starts_with("channel-") {
                    let members = orchestrator.channel_member_ids(&topic);
                    // Capture legacy membership before removing its last live proof.
                    // An unknown-topic unsubscribe must not manufacture a channel.
                    if !members.is_empty() {
                        orchestrator.record_channel_members(&topic, members)?;
                    }
                }
                let run = orchestrator
                    .get_run_mut(&id)
                    .ok_or_else(|| AgentError::NotFound {
                        id: id.as_str().to_string(),
                    })?;
                let before = run.spec.subscriptions.len();
                run.spec.subscriptions.retain(|sub| sub != &topic);
                Ok(before != run.spec.subscriptions.len())
            },
        )?;
        Ok(changed)
    }

    /// Return active durable channel members from one supervisor snapshot.
    pub fn topic_subscribers(&self, topic: &str) -> Result<Vec<AgentId>, AgentError> {
        if !valid_agent_topic(topic) {
            return Err(AgentError::InvalidInput {
                reason: "invalid Agent channel topic".into(),
            });
        }
        let snapshot = self.supervisor.snapshot()?;
        let mut subscribers = snapshot
            .runs
            .into_iter()
            .filter(|run| {
                !run.is_terminal() && run.spec.subscriptions.iter().any(|sub| sub == topic)
            })
            .map(|run| run.spec.id)
            .collect::<Vec<_>>();
        subscribers.sort();
        Ok(subscribers)
    }

    pub fn lease_next_pending(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
    ) -> Result<Option<crate::PendingAgentMessageDelivery>, AgentError> {
        let id = id.clone();
        let (_, delivery) = self.supervisor.transact(
            event_id,
            "agent_control_pending_lease",
            move |orchestrator| {
                if orchestrator
                    .get_run(&id)
                    .is_some_and(|run| run.status == AgentStatus::WaitingForMessage)
                {
                    return Ok(None);
                }
                orchestrator.lease_next_pending_message(&id)
            },
        )?;
        Ok(delivery)
    }

    pub fn lease_pending_for_query(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        delivered: &std::collections::BTreeSet<String>,
    ) -> Result<Vec<crate::PendingAgentMessageDelivery>, AgentError> {
        // Most model rounds have no new mail. Avoid appending a full supervisor
        // snapshot for every empty poll; the transaction rechecks eligibility
        // against cancellation and acknowledgements under the journal lock.
        let snapshot = self.supervisor.snapshot()?;
        let run = snapshot
            .runs
            .iter()
            .find(|run| run.spec.id == *id)
            .ok_or_else(|| AgentError::NotFound {
                id: id.as_str().to_string(),
            })?;
        if run.status != AgentStatus::Running
            || !run.pending_message_history.iter().any(|record| {
                record.acked_at_ms.is_none() && !delivered.contains(&record.message_id)
            })
        {
            return Ok(Vec::new());
        }
        let (_, messages) = self.supervisor.transact(
            event_id,
            "agent_control_query_pending_lease",
            |orchestrator| orchestrator.lease_pending_messages_for_query(id, delivered),
        )?;
        Ok(messages)
    }

    pub fn ack_pending(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        message_id: impl Into<String>,
    ) -> Result<(), AgentError> {
        self.ack_pending_inner(event_id.into(), id, message_id.into(), false)
    }

    /// A completed query may acknowledge its delivery only while still Running.
    /// Interrupt/cancel wins atomically against a stale query's acknowledgement.
    pub fn ack_worker_pending(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        message_id: impl Into<String>,
    ) -> Result<(), AgentError> {
        self.ack_pending_inner(event_id.into(), id, message_id.into(), true)
    }

    fn ack_pending_inner(
        &self,
        event_id: String,
        id: &AgentId,
        message_id: String,
        require_running: bool,
    ) -> Result<(), AgentError> {
        let id = id.clone();
        self.supervisor
            .commit(event_id, "agent_control_pending_ack", move |orchestrator| {
                if require_running
                    && !orchestrator
                        .get_run(&id)
                        .is_some_and(|run| run.status == AgentStatus::Running)
                {
                    return Err(AgentError::InvalidInput {
                        reason: "interrupted query cannot acknowledge a message".into(),
                    });
                }
                orchestrator.ack_pending_message(&id, &message_id)
            })?;
        self.receipt_wakes.notify();
        Ok(())
    }

    pub fn pending_message_status(
        &self,
        id: &AgentId,
        message_id: &str,
    ) -> Result<Option<PendingAgentMessageStatus>, AgentError> {
        self.supervisor.pending_message_status(id, message_id)
    }

    /// Accept a worker result only while its durable execution is still Running.
    /// The journal lock arbitrates against cancellation or another recorded result;
    /// callers must project the returned run, never their stale local result.
    /// A duplicate event returns its original decision, even after a later reopen.
    pub fn settle_worker(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        result: Result<Option<String>, String>,
    ) -> Result<crate::agent::AgentRun, AgentError> {
        let event_id = event_id.into();
        let mut settled = None;
        let commit =
            self.supervisor
                .commit(&event_id, "agent_control_worker_settle", |orchestrator| {
                    let run = orchestrator
                        .get_run(id)
                        .ok_or_else(|| AgentError::NotFound {
                            id: id.as_str().to_string(),
                        })?;
                    if run.status == AgentStatus::Running {
                        match result {
                            Ok(output) => {
                                if let Some(output) = output {
                                    orchestrator.update_output(id, output)?;
                                }
                                orchestrator.mark_finished(id)?;
                            }
                            Err(reason) => orchestrator.mark_failed(id, reason)?,
                        }
                    }
                    settled = orchestrator.get_run(id).cloned();
                    Ok(())
                })?;
        if commit.duplicate {
            let (kind, snapshot) = self
                .supervisor
                .committed_event_state(&event_id)?
                .ok_or_else(|| AgentError::ExecutionFailed {
                    reason: "worker settlement has no committed decision".into(),
                })?;
            if kind != "agent_control_worker_settle" {
                return Err(AgentError::InvalidInput {
                    reason: "worker settlement event belongs to another operation".into(),
                });
            }
            settled = snapshot.runs.into_iter().find(|run| run.spec.id == *id);
        }
        let settled = settled.ok_or_else(|| AgentError::NotFound {
            id: id.as_str().to_string(),
        })?;
        if settled.is_terminal() {
            self.mailbox_wakes.notify(id);
            self.receipt_wakes.notify();
        }
        Ok(settled)
    }

    pub fn complete(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        output: Option<String>,
    ) -> Result<(), AgentError> {
        let id = id.clone();
        let wake_agent_id = id.clone();
        self.supervisor
            .commit(event_id, "agent_control_complete", move |orchestrator| {
                if let Some(output) = output {
                    orchestrator.update_output(&id, output)?;
                }
                orchestrator.mark_finished(&id)
            })?;
        self.mailbox_wakes.notify(&wake_agent_id);
        Ok(())
    }

    pub fn fail(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
        reason: impl Into<String>,
    ) -> Result<(), AgentError> {
        let id = id.clone();
        let wake_agent_id = id.clone();
        let reason = reason.into();
        self.supervisor
            .commit(event_id, "agent_control_fail", move |orchestrator| {
                orchestrator.mark_failed(&id, reason)
            })?;
        self.mailbox_wakes.notify(&wake_agent_id);
        Ok(())
    }

    /// 将已完成的 Agent 持久化地重新打开为运行态（仅 `Finished` 可重开）。
    pub fn reopen(&self, event_id: impl Into<String>, id: &AgentId) -> Result<(), AgentError> {
        let id = id.clone();
        let wake_agent_id = id.clone();
        self.supervisor
            .commit(event_id, "agent_control_reopen", move |orchestrator| {
                orchestrator.reopen_finished(&id)
            })?;
        self.mailbox_wakes.notify(&wake_agent_id);
        Ok(())
    }

    /// Cancellation of a process-local query must preserve an independent pause
    /// or terminal decision. Explicit user TaskStop continues to use cancel_subtree.
    pub fn cancel_running_worker(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
    ) -> Result<(), AgentError> {
        self.supervisor
            .commit(event_id, "agent_control_worker_cancel", |orchestrator| {
                let run = orchestrator
                    .get_run(id)
                    .ok_or_else(|| AgentError::NotFound {
                        id: id.as_str().into(),
                    })?;
                if run.status == AgentStatus::Running {
                    orchestrator.cancel(id)?;
                }
                Ok(())
            })?;
        self.mailbox_wakes.notify(id);
        self.receipt_wakes.notify();
        Ok(())
    }

    pub fn cancel(&self, event_id: impl Into<String>, id: &AgentId) -> Result<(), AgentError> {
        let id = id.clone();
        let wake_agent_id = id.clone();
        self.supervisor
            .commit(event_id, "agent_control_cancel", move |orchestrator| {
                orchestrator.cancel(&id)
            })?;
        self.mailbox_wakes.notify(&wake_agent_id);
        Ok(())
    }

    /// 取消 `id` 及其全部**仍可取消**的后代，在**一次**日志提交里完成，返回实际被取消的 agent。
    ///
    /// 与 `cancel` 的区别：`cancel` 只取消 `id` 自己。内存版 `AgentControlPlane::cancel` 一直会级联，
    /// 持久版漏掉了，结果取消一个有子 agent 的 agent 之后，后代在日志里仍是 Running，
    /// 调用方也不知道要去触发它们的取消令牌，它们会继续消耗 token 和费用。
    ///
    /// - 已经是终态的后代（完成、失败、已取消）保持原样，不会被改写成 `Cancelled`。
    /// - 兄弟、祖先和其他分支不受影响。
    /// - 幂等：再次调用返回空列表。`supervisor.commit` 对已提交的 `event_id` 是重放安全的
    ///   （返回 `duplicate`，不再执行变更），所以崩溃后用同一个 event id 重试不会报错；
    ///   此时返回空列表，**调用方应当照样触发取消令牌**（令牌触发本身是幂等的）。
    /// - `id` 不存在返回错误，不当作空操作。
    pub fn cancel_subtree(
        &self,
        event_id: impl Into<String>,
        id: &AgentId,
    ) -> Result<Vec<AgentId>, AgentError> {
        let root = id.clone();
        let snapshot = self.supervisor.snapshot()?;
        if !snapshot.runs.iter().any(|run| run.spec.id == root) {
            return Err(AgentError::NotFound {
                id: root.as_str().to_string(),
            });
        }
        // 用来唤醒邮箱等待者：根与全部后代（含已终态的也无妨，唤醒是幂等的）。
        let mut wake_ids = vec![root.clone()];
        wake_ids.extend(
            descendants_of(&snapshot, Some(&root))
                .into_iter()
                .map(|item| item.id),
        );

        let cancelled = std::sync::Arc::new(std::sync::Mutex::new(Vec::<AgentId>::new()));
        let sink = cancelled.clone();
        self.supervisor.commit(
            event_id,
            "agent_control_cancel_subtree",
            move |orchestrator| {
                // 在提交内重新取快照：快照与提交之间可能有别的写入者（跨进程锁保护的是提交本身）。
                let current = orchestrator.snapshot();
                let mut targets = vec![root.clone()];
                targets.extend(
                    descendants_of(&current, Some(&root))
                        .into_iter()
                        .map(|item| item.id),
                );
                for target in targets {
                    let cancellable = orchestrator
                        .get_run(&target)
                        .is_some_and(|run| !run.is_terminal());
                    if cancellable {
                        orchestrator.cancel(&target)?;
                        if let Ok(mut guard) = sink.lock() {
                            guard.push(target);
                        }
                    }
                }
                Ok(())
            },
        )?;
        for wake in &wake_ids {
            self.mailbox_wakes.notify(wake);
        }
        let result = cancelled
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        Ok(result)
    }

    pub fn snapshot(&self, id: &AgentId) -> Result<AgentControlSnapshot, AgentError> {
        let snapshot = self.supervisor.snapshot()?;
        let run = snapshot
            .runs
            .into_iter()
            .find(|run| &run.spec.id == id)
            .ok_or_else(|| AgentError::NotFound {
                id: id.as_str().to_string(),
            })?;
        Ok(AgentControlSnapshot {
            id: run.spec.id,
            parent: run.control_parent,
            depth: run.control_depth,
            state: control_state(run.status),
            tokens_used: run.control_tokens_used,
            cost_usd: run.control_cost_microusd as f64 / 1_000_000.0,
        })
    }

    /// 列出 `caller` 的全部后代（子、孙……），不含 `caller` 自己，也不含兄弟与祖先。
    ///
    /// `caller == None` 表示主（根）会话：返回本控制平面里的所有 agent。
    /// 这是纯读取：只读监督器快照，不写日志、不改任何状态。
    ///
    /// 父子关系取自 `control_parent`（持久化字段）。沿树向下遍历时带环保护：
    /// 日志被篡改或损坏出现环时不会死循环，也不会重复返回同一个 agent。
    pub fn list_descendants(
        &self,
        caller: Option<&AgentId>,
    ) -> Result<Vec<AgentDescendant>, AgentError> {
        let snapshot = self.supervisor.snapshot()?;
        Ok(descendants_of(&snapshot, caller))
    }
}

fn subtree_message_id(event_id: &str, recipient: &AgentId) -> String {
    let mut hash = blake3::Hasher::new();
    hash.update(b"poem.subtree-message-recipient.v2\0");
    for part in [event_id, recipient.as_str()] {
        hash.update(&(part.len() as u64).to_le_bytes());
        hash.update(part.as_bytes());
    }
    format!("send-message-fanout-v2:{}", hash.finalize().to_hex())
}

/// Shared mailbox checks keep subtree broadcasts and channel batches atomic.
fn enqueue_pending_messages(
    orchestrator: &mut crate::AgentOrchestrator,
    messages: Vec<PendingAgentMessageInput>,
    capacity: usize,
) -> Result<(), AgentError> {
    for message in &messages {
        let recipient = orchestrator
            .get_run(&message.to)
            .ok_or_else(|| AgentError::NotFound {
                id: message.to.as_str().into(),
            })?;
        if recipient.is_terminal() {
            return Err(AgentError::InvalidInput {
                reason: format!("cannot send to terminal agent {}", message.to.as_str()),
            });
        }
        if recipient.control_message_ids.contains(&message.message_id) {
            return Err(AgentError::InvalidInput {
                reason: format!("duplicate message id: {}", message.message_id),
            });
        }
        if recipient
            .pending_message_history
            .iter()
            .filter(|record| record.acked_at_ms.is_none())
            .count()
            >= capacity
        {
            return Err(AgentError::TimedOut);
        }
    }
    for message in messages {
        orchestrator.queue_pending_message_with_id(
            &message.to,
            message.message_id.clone(),
            message.content,
        )?;
        orchestrator
            .get_run_mut(&message.to)
            .ok_or_else(|| AgentError::NotFound {
                id: message.to.as_str().into(),
            })?
            .control_message_ids
            .insert(message.message_id);
    }
    Ok(())
}

/// `list_descendants` 返回的一项。只含状态与预算类元数据，**不含提示词、输出正文或消息内容**。
#[derive(Debug, Clone, PartialEq)]
pub struct AgentDescendant {
    pub id: AgentId,
    pub parent: Option<AgentId>,
    pub role: String,
    pub depth: usize,
    pub state: ControlAgentState,
    pub background: bool,
    pub tokens_used: u64,
    pub cost_usd: f64,
}

/// Derive descendants from the caller's already verified snapshot, without
/// refreshing a separate state. This keeps authorization and read content on
/// the same commit. Results exclude the caller and are sorted by (depth, id).
pub fn descendants_of(
    snapshot: &AgentOrchestratorSnapshot,
    caller: Option<&AgentId>,
) -> Vec<AgentDescendant> {
    let mut children: BTreeMap<Option<&AgentId>, Vec<&crate::agent::AgentRun>> = BTreeMap::new();
    for run in &snapshot.runs {
        children
            .entry(run.control_parent.as_ref())
            .or_default()
            .push(run);
    }
    let mut out = Vec::new();
    let mut visited = std::collections::BTreeSet::new();
    let mut stack: Vec<Option<&AgentId>> = vec![caller];
    while let Some(parent) = stack.pop() {
        for run in children.get(&parent).into_iter().flatten() {
            if !visited.insert(run.spec.id.clone()) {
                continue; // 环或重复：每个 agent 至多返回一次
            }
            out.push(AgentDescendant {
                id: run.spec.id.clone(),
                parent: run.control_parent.clone(),
                role: run.spec.role.clone(),
                depth: run.control_depth,
                state: control_state(run.status),
                background: run.spec.background,
                tokens_used: run.control_tokens_used,
                cost_usd: run.control_cost_microusd as f64 / 1_000_000.0,
            });
            stack.push(Some(&run.spec.id));
        }
    }
    // 调用者自己不能出现在结果里（环保护之外的双保险）。
    if let Some(caller) = caller {
        out.retain(|item| &item.id != caller);
    }
    out.sort_by(|a, b| a.depth.cmp(&b.depth).then_with(|| a.id.cmp(&b.id)));
    out
}

fn lineage_budget_totals(
    snapshot: &AgentOrchestratorSnapshot,
    id: &AgentId,
) -> Result<(u64, u64), AgentError> {
    let mut parents = std::collections::BTreeMap::new();
    for run in &snapshot.runs {
        parents.insert(run.spec.id.clone(), run.control_parent.clone());
    }
    let lineage_root = |candidate: &AgentId| -> Result<AgentId, AgentError> {
        let mut current = candidate.clone();
        let mut visited = std::collections::BTreeSet::new();
        while let Some(Some(parent)) = parents.get(&current) {
            if !visited.insert(current.clone()) {
                return Err(AgentError::InvalidInput {
                    reason: "agent control parent cycle detected".to_string(),
                });
            }
            current = parent.clone();
        }
        Ok(current)
    };
    let root = lineage_root(id)?;
    let mut tokens = 0u64;
    let mut cost = 0u64;
    for run in &snapshot.runs {
        if lineage_root(&run.spec.id)? != root {
            continue;
        }
        tokens = tokens.saturating_add(run.control_tokens_used);
        cost = cost.saturating_add(run.control_cost_microusd);
        for reservation in run.control_budget_reservations.values() {
            tokens = tokens.saturating_add(reservation.tokens);
            cost = cost.saturating_add(reservation.cost_microusd);
        }
    }
    Ok((tokens, cost))
}

fn control_state(status: AgentStatus) -> ControlAgentState {
    match status {
        AgentStatus::Idle => ControlAgentState::Registered,
        AgentStatus::Running => ControlAgentState::Running,
        AgentStatus::WaitingForMessage => ControlAgentState::Suspended,
        AgentStatus::Finished => ControlAgentState::Completed,
        AgentStatus::Failed => ControlAgentState::Failed,
        AgentStatus::Cancelled => ControlAgentState::Cancelled,
    }
}

fn ensure_wall_time(started_at_ms: Option<u64>, max_wall_time: Duration) -> Result<(), AgentError> {
    let Some(started_at_ms) = started_at_ms else {
        return Ok(());
    };
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    if now_ms.saturating_sub(started_at_ms) > max_wall_time.as_millis() as u64 {
        return Err(AgentError::TimedOut);
    }
    Ok(())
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

    fn temp_supervisor() -> Arc<DurableAgentSupervisor> {
        let root =
            std::env::temp_dir().join(format!("poem-durable-control-{}", uuid::Uuid::new_v4()));
        Arc::new(DurableAgentSupervisor::open(root.join("agent.jsonl")).unwrap())
    }

    #[test]
    fn worker_settlement_preserves_independent_terminal_and_suspended_decisions() {
        for state in [
            AgentStatus::Cancelled,
            AgentStatus::Finished,
            AgentStatus::Failed,
            AgentStatus::WaitingForMessage,
        ] {
            for result in [
                Ok(Some("stale output".to_string())),
                Err("stale failure".to_string()),
            ] {
                let supervisor = temp_supervisor();
                let plane = DurableAgentControlPlane::with_defaults(supervisor.clone());
                let id = AgentId::new("settled-worker").unwrap();
                plane.launch("launch", None, spec(id.as_str())).unwrap();
                plane
                    .queue_pending("queue", "queued-report", &id, "preserved message")
                    .unwrap();
                plane.charge("charge", &id, 3, 0.25).unwrap();
                let external = DurableAgentControlPlane::with_defaults(Arc::new(
                    DurableAgentSupervisor::open(supervisor.journal_path()).unwrap(),
                ));
                match state {
                    AgentStatus::Cancelled => external.cancel("external", &id).unwrap(),
                    AgentStatus::Finished => external
                        .complete("external", &id, Some("accepted output".into()))
                        .unwrap(),
                    AgentStatus::Failed => {
                        external.fail("external", &id, "accepted failure").unwrap()
                    }
                    _ => {
                        external
                            .supervisor
                            .commit("external", "fixture-suspend", |orchestrator| {
                                orchestrator.get_run_mut(&id).unwrap().status = state;
                                Ok(())
                            })
                            .unwrap();
                    }
                }
                let expected = external.supervisor.snapshot().unwrap();
                let accepted = plane.settle_worker("settle", &id, result).unwrap();
                assert_eq!(accepted, expected.runs[0]);
                assert_eq!(plane.supervisor.snapshot().unwrap(), expected);
                assert_eq!(
                    DurableAgentSupervisor::open(supervisor.journal_path())
                        .unwrap()
                        .snapshot()
                        .unwrap(),
                    expected
                );
            }
        }
    }

    #[test]
    fn worker_settlement_retry_returns_original_decision_without_finishing_a_reopened_run() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::with_defaults(supervisor.clone());
        let id = AgentId::new("settlement-retry").unwrap();
        plane.launch("launch", None, spec(id.as_str())).unwrap();
        let completed = plane
            .settle_worker("settle-first", &id, Ok(Some("first result".into())))
            .unwrap();
        assert_eq!(completed.status, AgentStatus::Finished);
        plane.reopen("reopen", &id).unwrap();
        let before = supervisor.snapshot().unwrap();
        let bytes = std::fs::read(supervisor.journal_path()).unwrap();
        let independent = DurableAgentControlPlane::with_defaults(Arc::new(
            DurableAgentSupervisor::open(supervisor.journal_path()).unwrap(),
        ));
        assert_eq!(
            independent
                .settle_worker("settle-first", &id, Err("late retry".into()))
                .unwrap(),
            completed
        );
        assert_eq!(supervisor.snapshot().unwrap(), before);
        assert_eq!(std::fs::read(supervisor.journal_path()).unwrap(), bytes);
        let failed = plane
            .settle_worker("settle-second", &id, Err("second round failed".into()))
            .unwrap();
        assert_eq!(failed.status, AgentStatus::Failed);
        assert_eq!(failed.error.as_deref(), Some("second round failed"));
    }

    #[test]
    fn worker_settlement_and_independent_cancel_have_one_authoritative_winner() {
        for _ in 0..8 {
            let supervisor = temp_supervisor();
            let plane = DurableAgentControlPlane::with_defaults(supervisor.clone());
            let id = AgentId::new("settlement-race").unwrap();
            plane.launch("launch", None, spec(id.as_str())).unwrap();
            let external = DurableAgentControlPlane::with_defaults(Arc::new(
                DurableAgentSupervisor::open(supervisor.journal_path()).unwrap(),
            ));
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let peer_barrier = barrier.clone();
            let peer_id = id.clone();
            let peer = std::thread::spawn(move || {
                peer_barrier.wait();
                external.cancel("external-cancel", &peer_id).unwrap();
            });
            barrier.wait();
            let decision = plane
                .settle_worker("settle", &id, Ok(Some("result".into())))
                .unwrap();
            peer.join().unwrap();
            let final_run = supervisor.snapshot().unwrap().runs.remove(0);
            assert_eq!(
                final_run, decision,
                "cancellation after an accepted completion is already a no-op"
            );
            assert!(matches!(
                decision.status,
                AgentStatus::Finished | AgentStatus::Cancelled
            ));
        }
    }

    #[test]
    fn durable_launch_usage_and_restart_recovery_share_one_journal() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::new(
            supervisor,
            AgentBudget {
                max_depth: 1,
                max_concurrent_children: 1,
                max_tokens: 10,
                max_cost_usd: 1.0,
                max_wall_time: Duration::from_secs(60),
            },
            1,
        )
        .unwrap();
        let root = AgentId::new("root").unwrap();
        let child = AgentId::new("child").unwrap();
        plane.launch("launch-root", None, spec("root")).unwrap();
        plane
            .launch("launch-child", Some(&root), spec("child"))
            .unwrap();
        plane.charge("charge-child", &child, 4, 0.25).unwrap();
        drop(plane);

        let restored = DurableAgentControlPlane::with_defaults(Arc::new(
            DurableAgentSupervisor::open(path).unwrap(),
        ));
        let snapshot = restored.snapshot(&child).unwrap();
        assert_eq!(snapshot.parent, Some(root));
        assert_eq!(snapshot.depth, 1);
        assert_eq!(snapshot.tokens_used, 4);
        assert_eq!(snapshot.cost_usd, 0.25);
    }

    #[test]
    fn durable_reopen_only_accepts_completed_and_survives_restart() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::with_defaults(supervisor);
        let done = AgentId::new("done").unwrap();
        let cancelled = AgentId::new("cancelled").unwrap();
        plane.launch("launch-done", None, spec("done")).unwrap();
        plane
            .launch("launch-cancelled", None, spec("cancelled"))
            .unwrap();
        plane.start("start-done", &done).unwrap();
        plane.complete("complete-done", &done, None).unwrap();
        plane.cancel("cancel-cancelled", &cancelled).unwrap();

        assert!(plane.reopen("reopen-cancelled", &cancelled).is_err());
        plane.reopen("reopen-done", &done).unwrap();
        assert_eq!(
            plane.snapshot(&done).unwrap().state,
            ControlAgentState::Running
        );
        drop(plane);

        let restored = DurableAgentControlPlane::with_defaults(Arc::new(
            DurableAgentSupervisor::open(path).unwrap(),
        ));
        assert_eq!(
            restored.snapshot(&done).unwrap().state,
            ControlAgentState::Running
        );
        assert_eq!(
            restored.snapshot(&cancelled).unwrap().state,
            ControlAgentState::Cancelled
        );
    }

    fn tree_plane() -> DurableAgentControlPlane {
        DurableAgentControlPlane::new(
            temp_supervisor(),
            AgentBudget {
                max_depth: 6,
                max_concurrent_children: 8,
                ..AgentBudget::default()
            },
            1,
        )
        .unwrap()
    }

    fn ids(items: &[AgentDescendant]) -> Vec<&str> {
        items.iter().map(|item| item.id.as_str()).collect()
    }

    /// root ── a ── a1 ── a1x
    ///      │    └─ a2
    ///      └─ b ── b1
    fn build_tree(plane: &DurableAgentControlPlane) {
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.launch("l-root", None, spec("root")).unwrap();
        plane.launch("l-a", Some(&id("root")), spec("a")).unwrap();
        plane.launch("l-b", Some(&id("root")), spec("b")).unwrap();
        plane.launch("l-a1", Some(&id("a")), spec("a1")).unwrap();
        plane.launch("l-a2", Some(&id("a")), spec("a2")).unwrap();
        plane.launch("l-b1", Some(&id("b")), spec("b1")).unwrap();
        plane.launch("l-a1x", Some(&id("a1")), spec("a1x")).unwrap();
    }

    #[test]
    fn pending_batch_is_atomic_idempotent_and_wakes_each_recipient() {
        let plane = tree_plane();
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.launch("batch-a", None, spec("batch-a")).unwrap();
        plane.launch("batch-b", None, spec("batch-b")).unwrap();
        let mut wake_a = plane.subscribe_mailbox(&id("batch-a"));
        let mut wake_b = plane.subscribe_mailbox(&id("batch-b"));
        let batch = vec![
            PendingAgentMessageInput {
                message_id: "batch-msg-a".into(),
                to: id("batch-a"),
                content: "hello".into(),
            },
            PendingAgentMessageInput {
                message_id: "batch-msg-b".into(),
                to: id("batch-b"),
                content: "hello".into(),
            },
        ];
        plane
            .queue_pending_batch("batch-event", batch.clone())
            .unwrap();
        assert!(wake_a.receiver.try_recv().is_ok());
        assert!(wake_b.receiver.try_recv().is_ok());
        // Replaying the durable event is a no-op and does not duplicate messages.
        plane
            .queue_pending_batch("batch-event", batch.clone())
            .unwrap();
        assert!(
            wake_a.receiver.try_recv().is_err(),
            "a committed replay must not notify recipients again"
        );
        assert!(wake_b.receiver.try_recv().is_err());
        assert!(
            plane
                .pending_message_status(&id("batch-a"), "batch-msg-a")
                .unwrap()
                .is_some()
        );
        assert!(
            plane
                .pending_message_status(&id("batch-b"), "batch-msg-b")
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn pending_batch_capacity_failure_leaves_every_recipient_unchanged() {
        let plane = tree_plane(); // mailbox capacity = 1
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.launch("atomic-a", None, spec("atomic-a")).unwrap();
        plane.launch("atomic-b", None, spec("atomic-b")).unwrap();
        plane
            .queue_pending("fill-b", "already-pending", &id("atomic-b"), "full")
            .unwrap();
        let batch = vec![
            PendingAgentMessageInput {
                message_id: "new-a".into(),
                to: id("atomic-a"),
                content: "new".into(),
            },
            PendingAgentMessageInput {
                message_id: "new-b".into(),
                to: id("atomic-b"),
                content: "new".into(),
            },
        ];
        assert!(
            plane
                .queue_pending_batch("must-not-partially-commit", batch)
                .is_err()
        );
        assert!(
            plane
                .pending_message_status(&id("atomic-a"), "new-a")
                .unwrap()
                .is_none()
        );
        assert!(
            plane
                .pending_message_status(&id("atomic-b"), "already-pending")
                .unwrap()
                .is_some()
        );
        assert!(
            plane
                .pending_message_status(&id("atomic-b"), "new-b")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn pending_batch_rejects_duplicate_recipients_before_commit() {
        let plane = tree_plane();
        let id = AgentId::new("duplicate-target").unwrap();
        plane
            .launch("duplicate-target-launch", None, spec("duplicate-target"))
            .unwrap();
        let batch = vec![
            PendingAgentMessageInput {
                message_id: "duplicate-1".into(),
                to: id.clone(),
                content: "one".into(),
            },
            PendingAgentMessageInput {
                message_id: "duplicate-2".into(),
                to: id.clone(),
                content: "two".into(),
            },
        ];
        assert!(
            plane
                .queue_pending_batch("duplicate-target-event", batch)
                .is_err()
        );
        assert!(
            plane
                .pending_message_status(&id, "duplicate-1")
                .unwrap()
                .is_none()
        );
        assert!(
            plane
                .pending_message_status(&id, "duplicate-2")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn subtree_broadcast_retry_preserves_original_receipts_after_tree_and_delivery_changes() {
        let plane = tree_plane();
        build_tree(&plane);
        let sender = AgentId::new("a").unwrap();
        let original = plane
            .queue_subtree_message("subtree-invocation", Some(&sender), "报告🦀")
            .unwrap();
        assert_eq!(
            original
                .iter()
                .map(|message| message.to.as_str())
                .collect::<Vec<_>>(),
            vec!["a1", "a1x", "a2"]
        );
        let leased = plane
            .lease_next_pending("subtree-lease", &original[0].to)
            .unwrap()
            .unwrap();
        plane
            .ack_pending("subtree-ack", &original[0].to, &leased.message_id)
            .unwrap();
        for message in &original {
            plane
                .cancel(format!("finish-{}", message.to.as_str()), &message.to)
                .unwrap();
        }
        let mut wakes = original
            .iter()
            .map(|message| plane.subscribe_mailbox(&message.to))
            .collect::<Vec<_>>();
        // Replaying with no active descendants is still an acceptance read.
        let before = std::fs::read(plane.supervisor.journal_path()).unwrap();
        assert_eq!(
            plane
                .queue_subtree_message("subtree-invocation", Some(&sender), "报告🦀")
                .unwrap(),
            original
        );
        assert_eq!(
            std::fs::read(plane.supervisor.journal_path()).unwrap(),
            before
        );
        plane
            .launch("subtree-new-child", Some(&sender), spec("a3"))
            .unwrap();
        let snapshot = plane.supervisor.snapshot().unwrap();
        assert_eq!(
            plane
                .queue_subtree_message("subtree-invocation", Some(&sender), "报告🦀")
                .unwrap(),
            original
        );
        assert_eq!(plane.supervisor.snapshot().unwrap(), snapshot);
        assert!(
            wakes
                .iter_mut()
                .all(|wake| wake.receiver.try_recv().is_err())
        );
        assert!(
            plane
                .pending_message_status(&AgentId::new("a3").unwrap(), &original[0].message_id)
                .unwrap()
                .is_none()
        );
        let error = plane
            .queue_subtree_message("subtree-invocation", Some(&sender), "changed input")
            .unwrap_err();
        assert!(error.to_string().contains("different input"));
        let error = plane
            .queue_subtree_message("subtree-invocation", None, "报告🦀")
            .unwrap_err();
        assert!(error.to_string().contains("different input"));
        assert_eq!(plane.supervisor.snapshot().unwrap(), snapshot);
        let restored = DurableAgentControlPlane::with_defaults(Arc::new(
            DurableAgentSupervisor::open(plane.supervisor.journal_path()).unwrap(),
        ));
        assert_eq!(
            restored
                .queue_subtree_message("subtree-invocation", Some(&sender), "报告🦀")
                .unwrap(),
            original
        );
        plane.cancel("subtree-sender-finished", &sender).unwrap();
        let terminal = std::fs::read(plane.supervisor.journal_path()).unwrap();
        assert!(
            plane
                .queue_subtree_message("subtree-invocation", Some(&sender), "报告🦀")
                .is_err()
        );
        assert_eq!(
            std::fs::read(plane.supervisor.journal_path()).unwrap(),
            terminal
        );
    }

    #[test]
    fn subtree_broadcast_capacity_and_invalid_scope_fail_atomically_without_wakes() {
        let plane = tree_plane(); // one unacknowledged message per recipient
        build_tree(&plane);
        let sender = AgentId::new("a").unwrap();
        let full = AgentId::new("a2").unwrap();
        plane
            .queue_pending(
                "subtree-full",
                "subtree-full-message",
                &full,
                "already full",
            )
            .unwrap();
        let mut wake = plane.subscribe_mailbox(&AgentId::new("a1").unwrap());
        let before = std::fs::read(plane.supervisor.journal_path()).unwrap();
        assert!(
            plane
                .queue_subtree_message(
                    "subtree-capacity",
                    Some(&sender),
                    "must not partially enqueue"
                )
                .is_err()
        );
        assert!(
            plane
                .queue_subtree_message(
                    "subtree-unknown",
                    Some(&AgentId::new("missing").unwrap()),
                    "x"
                )
                .is_err()
        );
        assert!(
            plane
                .queue_subtree_message("subtree-leaf", Some(&AgentId::new("a1x").unwrap()), "x")
                .is_err()
        );
        for content in [" ".to_string(), "中".repeat(10_923)] {
            assert!(
                plane
                    .queue_subtree_message("subtree-invalid-body", None, content)
                    .is_err()
            );
        }
        assert_eq!(
            std::fs::read(plane.supervisor.journal_path()).unwrap(),
            before
        );
        assert!(wake.receiver.try_recv().is_err());
        let outstanding = plane
            .lease_next_pending("subtree-full-lease", &full)
            .unwrap()
            .unwrap();
        plane
            .ack_pending("subtree-full-ack", &full, &outstanding.message_id)
            .unwrap();
        let accepted = plane
            .queue_subtree_message(
                "subtree-capacity",
                Some(&sender),
                "must not partially enqueue",
            )
            .unwrap();
        assert_eq!(
            accepted.len(),
            3,
            "a failed attempt must not consume the invocation ID"
        );
        assert!(wake.receiver.try_recv().is_ok());
        assert!(wake.receiver.try_recv().is_err());
    }

    #[test]
    fn subtree_broadcast_recipient_bound_is_enforced_only_for_first_acceptance() {
        let plane = DurableAgentControlPlane::new(
            temp_supervisor(),
            AgentBudget {
                max_concurrent_children: 40,
                ..AgentBudget::default()
            },
            1,
        )
        .unwrap();
        for index in 0..33 {
            plane
                .launch(
                    format!("limit-launch-{index}"),
                    None,
                    spec(&format!("limit-{index:02}")),
                )
                .unwrap();
        }
        let before = std::fs::read(plane.supervisor.journal_path()).unwrap();
        assert!(
            plane
                .queue_subtree_message("limit-broadcast", None, "status")
                .is_err()
        );
        assert_eq!(
            std::fs::read(plane.supervisor.journal_path()).unwrap(),
            before
        );
        plane
            .cancel("limit-free", &AgentId::new("limit-32").unwrap())
            .unwrap();
        let original = plane
            .queue_subtree_message("limit-broadcast", None, "status")
            .unwrap();
        assert_eq!(original.len(), 32);
        assert!(
            original
                .iter()
                .all(|message| message.message_id.len() < 256)
        );
        plane
            .launch("limit-later-agent", None, spec("limit-later"))
            .unwrap();
        let before = std::fs::read(plane.supervisor.journal_path()).unwrap();
        assert_eq!(
            plane
                .queue_subtree_message("limit-broadcast", None, "status")
                .unwrap(),
            original
        );
        assert_eq!(
            std::fs::read(plane.supervisor.journal_path()).unwrap(),
            before
        );
    }

    #[test]
    fn subtree_broadcast_competing_supervisors_accept_one_input_and_replay_one_recipient_set() {
        for same_input in [false, true] {
            let supervisor = temp_supervisor();
            let plane = DurableAgentControlPlane::with_defaults(supervisor.clone());
            plane
                .launch("broadcast-race-target", None, spec("race-target"))
                .unwrap();
            let barrier = Arc::new(std::sync::Barrier::new(2));
            let mut workers = Vec::new();
            for input in ["alpha", if same_input { "alpha" } else { "beta" }] {
                let plane = DurableAgentControlPlane::with_defaults(Arc::new(
                    DurableAgentSupervisor::open(supervisor.journal_path()).unwrap(),
                ));
                let barrier = barrier.clone();
                workers.push(std::thread::spawn(move || {
                    barrier.wait();
                    plane.queue_subtree_message("racing-broadcast", None, input)
                }));
            }
            let outcomes = workers
                .into_iter()
                .map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>();
            assert_eq!(
                outcomes.iter().filter(|result| result.is_ok()).count(),
                if same_input { 2 } else { 1 }
            );
            if same_input {
                assert_eq!(outcomes[0].as_ref().unwrap(), outcomes[1].as_ref().unwrap());
            } else {
                assert!(
                    outcomes
                        .iter()
                        .find(|result| result.is_err())
                        .unwrap()
                        .as_ref()
                        .unwrap_err()
                        .to_string()
                        .contains("different input")
                );
            }
            let snapshot = supervisor.snapshot().unwrap();
            assert_eq!(snapshot.runs[0].pending_message_history.len(), 1);
            assert_eq!(snapshot.runs[0].pending_messages.len(), 1);
            assert_eq!(
                std::fs::read_to_string(supervisor.journal_path())
                    .unwrap()
                    .lines()
                    .count(),
                2
            );
        }
    }

    #[test]
    fn channel_descriptions_preserve_posts_membership_creation_and_original_acceptance() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::with_defaults(supervisor);
        let original = plane
            .upsert_topic_description("description-first", "channel-purpose", None, "协作约定🦀")
            .unwrap();
        assert_eq!(original.description.as_deref(), Some("协作约定🦀"));
        assert!(original.created_at_ms.is_some());
        assert!(original.created_by.is_none());
        assert!(original.member_ids.is_empty());
        let agent = AgentId::new("purpose-member").unwrap();
        plane
            .launch("purpose-member-launch", None, spec(agent.as_str()))
            .unwrap();
        plane
            .subscribe_topic("purpose-member-join", &agent, "channel-purpose")
            .unwrap();
        plane
            .append_topic_post(
                "purpose-note",
                "channel-purpose",
                None,
                &"a".repeat(64),
                "[Agent channel #channel-purpose from main]\nretained report",
            )
            .unwrap();
        let mut wake = plane.subscribe_mailbox(&agent);
        let before = plane.supervisor.snapshot().unwrap();
        let updated = plane
            .upsert_topic_description(
                "description-second",
                "channel-purpose",
                Some(&agent),
                "new agreement",
            )
            .unwrap();
        assert_eq!(updated.created_at_ms, original.created_at_ms);
        assert_eq!(updated.created_by, original.created_by);
        let cleared = plane
            .upsert_topic_description("description-clear", "channel-purpose", None, "")
            .unwrap();
        assert_eq!(cleared.description.as_deref(), Some(""));
        assert_eq!(cleared.created_at_ms, original.created_at_ms);
        let after = plane.supervisor.snapshot().unwrap();
        assert_eq!(after.runs, before.runs);
        assert_eq!(after.events, before.events);
        assert_eq!(after.message_count, before.message_count);
        assert_eq!(after.channel_archive_posts, before.channel_archive_posts);
        assert!(wake.receiver.try_recv().is_err());
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            plane
                .upsert_topic_description(
                    "description-first",
                    "channel-purpose",
                    None,
                    "协作约定🦀"
                )
                .unwrap(),
            original
        );
        for (topic, sender, description) in [
            ("channel-purpose", None, "different"),
            ("channel-other", None, "协作约定🦀"),
            ("channel-purpose", Some(&agent), "协作约定🦀"),
        ] {
            assert!(
                plane
                    .upsert_topic_description("description-first", topic, sender, description)
                    .unwrap_err()
                    .to_string()
                    .contains("different input")
            );
        }
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let restored = DurableAgentSupervisor::open(path)
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(restored, after);
        assert_eq!(
            restored.channel_registry["channel-purpose"]
                .description
                .as_deref(),
            Some("")
        );
    }

    #[test]
    fn channel_description_byte_limits_and_current_membership_are_enforced_without_partial_writes()
    {
        let plane = tree_plane();
        let agent = AgentId::new("description-author").unwrap();
        let outsider = AgentId::new("description-outsider").unwrap();
        for id in [&agent, &outsider] {
            plane
                .launch(format!("launch-{}", id.as_str()), None, spec(id.as_str()))
                .unwrap();
        }
        plane
            .create_topic_as(
                "description-create",
                vec![agent.clone()],
                "channel-authored",
                Some(&agent),
            )
            .unwrap();
        let creation =
            plane.supervisor.snapshot().unwrap().channel_registry["channel-authored"].clone();
        assert_eq!(creation.created_by, Some(agent.clone()));
        assert!(creation.created_at_ms.is_some());
        let boundary = format!("{}ab", "中".repeat(170));
        assert_eq!(boundary.len(), 512);
        plane
            .upsert_topic_description(
                "description-512",
                "channel-authored",
                Some(&agent),
                boundary.clone(),
            )
            .unwrap();
        let before = std::fs::read(plane.supervisor.journal_path()).unwrap();
        assert!(
            plane
                .upsert_topic_description(
                    "description-513",
                    "channel-authored",
                    None,
                    format!("{boundary}x")
                )
                .is_err()
        );
        assert!(
            plane
                .upsert_topic_description(
                    "description-outside",
                    "channel-authored",
                    Some(&outsider),
                    "outside"
                )
                .is_err()
        );
        assert!(
            plane
                .upsert_topic_description(
                    "description-child-create",
                    "channel-unknown",
                    Some(&agent),
                    "unknown"
                )
                .is_err()
        );
        assert_eq!(
            std::fs::read(plane.supervisor.journal_path()).unwrap(),
            before
        );
        plane
            .unsubscribe_topic("description-revoke", &agent, "channel-authored")
            .unwrap();
        let revoked = std::fs::read(plane.supervisor.journal_path()).unwrap();
        assert!(
            plane
                .upsert_topic_description(
                    "description-512",
                    "channel-authored",
                    Some(&agent),
                    boundary.clone()
                )
                .is_err()
        );
        assert!(
            plane
                .upsert_topic_description(
                    "description-former",
                    "channel-authored",
                    Some(&agent),
                    "former"
                )
                .is_err()
        );
        assert_eq!(
            std::fs::read(plane.supervisor.journal_path()).unwrap(),
            revoked
        );
        plane
            .subscribe_topic("description-rejoin", &agent, "channel-authored")
            .unwrap();
        plane.cancel("description-terminal", &agent).unwrap();
        let terminal = std::fs::read(plane.supervisor.journal_path()).unwrap();
        assert!(
            plane
                .upsert_topic_description(
                    "description-512",
                    "channel-authored",
                    Some(&agent),
                    boundary
                )
                .is_err()
        );
        assert_eq!(
            std::fs::read(plane.supervisor.journal_path()).unwrap(),
            terminal
        );
    }

    #[test]
    fn channel_description_migration_keeps_unknown_creation_and_rejects_invalid_metadata() {
        let plane = tree_plane();
        let agent = AgentId::new("legacy-description-member").unwrap();
        plane
            .launch("legacy-description-launch", None, spec(agent.as_str()))
            .unwrap();
        plane
            .subscribe_topic("legacy-description-join", &agent, "channel-legacy-purpose")
            .unwrap();
        let metadata = plane
            .upsert_topic_description(
                "legacy-description-update",
                "channel-legacy-purpose",
                None,
                "document old channel",
            )
            .unwrap();
        assert!(metadata.created_at_ms.is_none());
        assert!(metadata.created_by.is_none());
        // Explicit create on an existing legacy channel must not invent its age.
        plane
            .create_topic(
                "legacy-description-create",
                Vec::new(),
                "channel-legacy-purpose",
            )
            .unwrap();
        let snapshot = plane.supervisor.snapshot().unwrap();
        assert!(
            snapshot.channel_registry["channel-legacy-purpose"]
                .created_at_ms
                .is_none()
        );
        let mut corrupt = snapshot.clone();
        corrupt
            .channel_registry
            .get_mut("channel-legacy-purpose")
            .unwrap()
            .description = Some("x".repeat(513));
        assert!(crate::AgentOrchestrator::from_snapshot(corrupt).is_err());
        let mut corrupt = snapshot.clone();
        corrupt
            .channel_registry
            .get_mut("channel-legacy-purpose")
            .unwrap()
            .created_by = Some(agent);
        assert!(crate::AgentOrchestrator::from_snapshot(corrupt).is_err());
        let mut corrupt = snapshot;
        let metadata = corrupt
            .channel_registry
            .get_mut("channel-legacy-purpose")
            .unwrap();
        metadata.created_at_ms = Some(1);
        metadata.created_by = Some(AgentId::new("unrecorded-creator").unwrap());
        assert!(crate::AgentOrchestrator::from_snapshot(corrupt).is_err());
    }

    #[test]
    fn channel_description_competing_supervisors_choose_one_acceptance() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let mut workers = Vec::new();
        for description in ["alpha", "beta"] {
            let plane = DurableAgentControlPlane::with_defaults(Arc::new(
                DurableAgentSupervisor::open(&path).unwrap(),
            ));
            let barrier = barrier.clone();
            workers.push(std::thread::spawn(move || {
                barrier.wait();
                (
                    description,
                    plane.upsert_topic_description(
                        "same-description-invocation",
                        "channel-race-purpose",
                        None,
                        description,
                    ),
                )
            }));
        }
        let outcomes = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            outcomes.iter().filter(|(_, result)| result.is_ok()).count(),
            1
        );
        let winner = outcomes.iter().find(|(_, result)| result.is_ok()).unwrap();
        let loser = outcomes.iter().find(|(_, result)| result.is_err()).unwrap();
        assert!(
            loser
                .1
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("different input")
        );
        assert_eq!(
            supervisor.snapshot().unwrap().channel_registry["channel-race-purpose"]
                .description
                .as_deref(),
            Some(winner.0)
        );
        assert_eq!(std::fs::read_to_string(path).unwrap().lines().count(), 1);
    }

    #[test]
    fn independent_channel_subscriptions_control_committed_delivery_and_replays() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::with_defaults(supervisor.clone());
        let parent = AgentId::new("notify-parent").unwrap();
        let child = AgentId::new("notify-child").unwrap();
        let sibling = AgentId::new("notify-sibling").unwrap();
        for (id, ancestor) in [(&parent, None), (&child, Some(&parent)), (&sibling, None)] {
            plane
                .launch(
                    format!("notify-launch-{}", id.as_str()),
                    ancestor,
                    spec(id.as_str()),
                )
                .unwrap();
        }
        let topic = "channel-notify";
        plane
            .create_topic(
                "notify-create",
                vec![parent.clone(), child.clone(), sibling.clone()],
                topic,
            )
            .unwrap();
        let publish = |event: &str, id: &str, reply: Option<&str>, targets: &[&AgentId]| {
            let suffix = reply
                .map(|parent| format!(" reply_to={parent}"))
                .unwrap_or_default();
            let content = format!("[Agent channel #{topic} from main{suffix}]\nreport {event}");
            let messages = targets
                .iter()
                .map(|to| PendingAgentMessageInput {
                    to: (*to).clone(),
                    message_id: format!("agent-channel:{id}:{}:{}", to.as_str(), "e".repeat(64)),
                    content: content.clone(),
                })
                .collect();
            plane.publish_subscribed_topic_post(event, topic, None, id, content, messages)
        };
        let root = "1".repeat(64);
        publish("notify-root", &root, None, &[&parent, &child, &sibling]).unwrap();
        let threads = crate::AgentChannelSubscriptions {
            channel_posts: false,
            thread_roots: std::iter::once(root.clone()).collect(),
        };
        let roots = crate::AgentChannelSubscriptions {
            channel_posts: true,
            thread_roots: Default::default(),
        };
        let muted = crate::AgentChannelSubscriptions {
            channel_posts: false,
            thread_roots: Default::default(),
        };
        let accepted = plane
            .set_topic_subscriptions(
                "notify-child-settings",
                Some(&parent),
                &child,
                topic,
                Some(threads.clone()),
            )
            .unwrap();
        assert_eq!(accepted, Some(threads.clone()));
        plane
            .set_topic_subscriptions("notify-parent-settings", None, &parent, topic, Some(roots))
            .unwrap();
        plane
            .set_topic_subscriptions(
                "notify-sibling-settings",
                None,
                &sibling,
                topic,
                Some(muted.clone()),
            )
            .unwrap();
        let mut parent_wake = plane.subscribe_mailbox(&parent);
        let mut child_wake = plane.subscribe_mailbox(&child);
        let mut sibling_wake = plane.subscribe_mailbox(&sibling);
        publish("notify-second-root", &"2".repeat(64), None, &[&parent]).unwrap();
        assert!(parent_wake.receiver.try_recv().is_ok());
        assert!(child_wake.receiver.try_recv().is_err());
        assert!(sibling_wake.receiver.try_recv().is_err());
        let reply = "3".repeat(64);
        publish("notify-thread-reply", &reply, Some(&root), &[&child]).unwrap();
        let nested = "4".repeat(64);
        publish("notify-nested-reply", &nested, Some(&reply), &[&child]).unwrap();
        assert_eq!(
            supervisor
                .snapshot()
                .unwrap()
                .channel_thread_root(topic, &nested)
                .unwrap(),
            root
        );
        assert!(child_wake.receiver.try_recv().is_ok());
        assert!(
            child_wake.receiver.try_recv().is_ok(),
            "both newly committed replies notify the subscribed worker"
        );
        assert!(parent_wake.receiver.try_recv().is_err());
        assert!(sibling_wake.receiver.try_recv().is_err());

        let before_omission = supervisor.snapshot().unwrap();
        assert!(
            publish(
                "notify-missing-new-subscriber",
                &"9".repeat(64),
                Some(&root),
                &[]
            )
            .is_err()
        );
        assert_eq!(
            supervisor.snapshot().unwrap(),
            before_omission,
            "newly enabled subscriber cannot be silently omitted by a stale selection"
        );
        plane
            .set_topic_subscriptions(
                "notify-parent-muted",
                None,
                &parent,
                topic,
                Some(muted.clone()),
            )
            .unwrap();
        let no_receivers = "5".repeat(64);
        publish("notify-zero-actual-recipients", &no_receivers, None, &[]).unwrap();
        let snapshot = supervisor.snapshot().unwrap();
        let stored = snapshot
            .channel_archive_posts
            .iter()
            .find(|post| post.post_id == no_receivers)
            .unwrap();
        assert!(stored.delivery.as_ref().unwrap().recipients.is_empty());
        assert!(parent_wake.receiver.try_recv().is_err());
        assert!(child_wake.receiver.try_recv().is_err());
        assert!(sibling_wake.receiver.try_recv().is_err());

        plane
            .set_topic_subscriptions(
                "notify-child-muted",
                None,
                &child,
                topic,
                Some(muted.clone()),
            )
            .unwrap();
        let before = std::fs::read(supervisor.journal_path()).unwrap();
        let stale = "6".repeat(64);
        assert!(publish("notify-stale-selection", &stale, Some(&root), &[&child]).is_err());
        assert_eq!(
            std::fs::read(supervisor.journal_path()).unwrap(),
            before,
            "revoked notification must roll back archive and queues"
        );
        assert_eq!(
            plane
                .set_topic_subscriptions(
                    "notify-child-settings",
                    Some(&parent),
                    &child,
                    topic,
                    Some(threads.clone())
                )
                .unwrap(),
            Some(threads.clone())
        );
        assert_eq!(
            std::fs::read(supervisor.journal_path()).unwrap(),
            before,
            "replay returns old acceptance without restoring old subscriptions"
        );
        assert_eq!(
            supervisor.snapshot().unwrap().channel_registry[topic].notification_subscriptions
                [&child],
            muted
        );
        assert!(
            plane
                .set_topic_subscriptions(
                    "notify-child-settings",
                    Some(&parent),
                    &child,
                    topic,
                    Some(muted.clone())
                )
                .unwrap_err()
                .to_string()
                .contains("different input")
        );
        assert!(
            plane
                .set_topic_subscriptions(
                    "notify-wrong-scope",
                    Some(&child),
                    &sibling,
                    topic,
                    Some(muted.clone())
                )
                .is_err()
        );
        assert_eq!(std::fs::read(supervisor.journal_path()).unwrap(), before);
        plane
            .set_topic_subscriptions(
                "notify-child-enabled",
                None,
                &child,
                topic,
                Some(threads.clone()),
            )
            .unwrap();
        publish("notify-stale-selection", &stale, Some(&root), &[&child]).unwrap();
        assert!(child_wake.receiver.try_recv().is_ok());
        plane
            .unsubscribe_topic("notify-child-leave", &child, topic)
            .unwrap();
        let left = supervisor.snapshot().unwrap();
        assert!(
            plane
                .set_topic_subscriptions("notify-after-leave", None, &child, topic, Some(threads))
                .is_err()
        );
        assert!(
            publish(
                "notify-after-leave-post",
                &"7".repeat(64),
                Some(&root),
                &[&child]
            )
            .is_err()
        );
        assert_eq!(supervisor.snapshot().unwrap(), left);
        plane
            .subscribe_topic("notify-child-rejoin", &child, topic)
            .unwrap();
        let restored = DurableAgentSupervisor::open(supervisor.journal_path())
            .unwrap()
            .snapshot()
            .unwrap();
        assert_eq!(
            restored.channel_registry[topic].notification_subscriptions[&child].thread_roots,
            std::iter::once(root.clone()).collect()
        );
        assert!(restored.channel_notification_enabled(topic, &child, Some(&root)));
        assert!(!restored.channel_notification_enabled(topic, &child, None));
        plane
            .set_topic_subscriptions("notify-child-legacy", None, &child, topic, None)
            .unwrap();
        assert!(
            supervisor
                .snapshot()
                .unwrap()
                .channel_notification_enabled(topic, &child, None)
        );
        assert!(supervisor.snapshot().unwrap().channel_notification_enabled(
            topic,
            &child,
            Some(&"8".repeat(64))
        ));
    }

    #[test]
    fn channel_subscription_metadata_validates_roots_members_and_legacy_bytes() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::with_defaults(supervisor.clone());
        let agent = AgentId::new("subscription-reader").unwrap();
        plane
            .launch("sub-root-launch", None, spec(agent.as_str()))
            .unwrap();
        plane
            .create_topic("sub-root-channel", vec![agent.clone()], "channel-roots")
            .unwrap();
        let root = "a".repeat(64);
        let reply = "b".repeat(64);
        plane
            .append_topic_post(
                "sub-root-post",
                "channel-roots",
                None,
                &root,
                "[Agent channel #channel-roots from main]\nroot",
            )
            .unwrap();
        plane
            .append_topic_post(
                "sub-reply-post",
                "channel-roots",
                None,
                &reply,
                format!("[Agent channel #channel-roots from main reply_to={root}]\nreply"),
            )
            .unwrap();
        let snapshot = supervisor.snapshot().unwrap();
        assert!(
            !serde_json::to_string(&snapshot)
                .unwrap()
                .contains("notification_subscriptions")
        );
        let legacy = r#"{"member_ids":["subscription-reader"]}"#;
        let metadata: crate::AgentChannelMetadata = serde_json::from_str(legacy).unwrap();
        assert_eq!(serde_json::to_string(&metadata).unwrap(), legacy);
        for bad in [reply.clone(), "c".repeat(64), "short".into()] {
            assert!(
                plane
                    .set_topic_subscriptions(
                        format!("bad-root-{bad}"),
                        None,
                        &agent,
                        "channel-roots",
                        Some(crate::AgentChannelSubscriptions {
                            channel_posts: false,
                            thread_roots: std::iter::once(bad).collect()
                        })
                    )
                    .is_err()
            );
        }
        assert_eq!(supervisor.snapshot().unwrap(), snapshot);
        let settings = crate::AgentChannelSubscriptions {
            channel_posts: false,
            thread_roots: std::iter::once(root.clone()).collect(),
        };
        plane
            .set_topic_subscriptions(
                "valid-root-config",
                None,
                &agent,
                "channel-roots",
                Some(settings.clone()),
            )
            .unwrap();
        let valid = supervisor.snapshot().unwrap();
        let mut corrupt = valid.clone();
        corrupt
            .channel_registry
            .get_mut("channel-roots")
            .unwrap()
            .notification_subscriptions
            .insert(AgentId::new("outsider").unwrap(), settings);
        assert!(crate::AgentOrchestrator::from_snapshot(corrupt).is_err());
        let mut corrupt = valid.clone();
        corrupt
            .channel_registry
            .get_mut("channel-roots")
            .unwrap()
            .notification_subscriptions
            .get_mut(&agent)
            .unwrap()
            .thread_roots
            .insert("bad".into());
        assert!(crate::AgentOrchestrator::from_snapshot(corrupt).is_err());
        let mut cycle = valid.clone();
        cycle.channel_archive_posts[0].content =
            format!("[Agent channel #channel-roots from main reply_to={reply}]\ncycle");
        assert!(cycle.channel_thread_root("channel-roots", &reply).is_err());
        assert!(valid.channel_thread_root("channel-other", &root).is_err());
    }

    #[test]
    fn competing_channel_subscription_calls_keep_one_input_and_acceptance() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::with_defaults(supervisor.clone());
        let id = AgentId::new("competing-subscriber").unwrap();
        plane
            .launch("sub-race-launch", None, spec(id.as_str()))
            .unwrap();
        plane
            .create_topic("sub-race-channel", vec![id.clone()], "channel-race-subs")
            .unwrap();
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let workers = [false, true]
            .into_iter()
            .map(|channel_posts| {
                let other = DurableAgentControlPlane::with_defaults(Arc::new(
                    DurableAgentSupervisor::open(supervisor.journal_path()).unwrap(),
                ));
                let barrier = barrier.clone();
                let id = id.clone();
                std::thread::spawn(move || {
                    barrier.wait();
                    (
                        channel_posts,
                        other.set_topic_subscriptions(
                            "same-subscription-call",
                            None,
                            &id,
                            "channel-race-subs",
                            Some(crate::AgentChannelSubscriptions {
                                channel_posts,
                                thread_roots: Default::default(),
                            }),
                        ),
                    )
                })
            })
            .collect::<Vec<_>>();
        let outcomes = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            outcomes.iter().filter(|(_, result)| result.is_ok()).count(),
            1
        );
        let winner = outcomes.iter().find(|(_, result)| result.is_ok()).unwrap();
        assert_eq!(
            supervisor.snapshot().unwrap().channel_registry["channel-race-subs"]
                .notification_subscriptions[&id]
                .channel_posts,
            winner.0
        );
        assert!(
            outcomes
                .iter()
                .find(|(_, result)| result.is_err())
                .unwrap()
                .1
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("different input")
        );
    }

    #[test]
    fn registered_channel_can_start_without_agents_and_membership_failures_are_atomic() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 1).unwrap();
        assert!(
            !serde_json::to_string(&plane.supervisor.snapshot().unwrap())
                .unwrap()
                .contains("channel_registry")
        );
        plane
            .create_topic("register-main-only", Vec::new(), "channel-main-only")
            .unwrap();
        let registered = plane.supervisor.snapshot().unwrap();
        assert!(registered.runs.is_empty());
        assert!(
            registered.channel_registry["channel-main-only"]
                .member_ids
                .is_empty()
        );
        let bytes = std::fs::read(&path).unwrap();
        plane
            .create_topic("register-main-only", Vec::new(), "channel-main-only")
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(
            plane
                .create_topic(
                    "register-missing-agent",
                    vec![AgentId::new("missing").unwrap()],
                    "channel-invalid-batch"
                )
                .is_err()
        );
        assert_eq!(
            plane.supervisor.snapshot().unwrap(),
            registered,
            "missing member must not leave a partial channel registration"
        );
        plane
            .append_topic_post(
                "main-only-note",
                "channel-main-only",
                None,
                &"8".repeat(64),
                "[Agent channel #channel-main-only from main]\nstandalone note",
            )
            .unwrap();
        let restored = DurableAgentSupervisor::open(path)
            .unwrap()
            .snapshot()
            .unwrap();
        assert!(restored.runs.is_empty());
        assert_eq!(restored.channel_archive_posts.len(), 1);
        assert!(restored.channel_archive_posts[0].member_ids.is_empty());
        let mut unknown_channel = restored.clone();
        unknown_channel.channel_registry.clear();
        assert!(crate::AgentOrchestrator::from_snapshot(unknown_channel).is_err());
        let mut invalid_metadata = restored;
        invalid_metadata.channel_registry.insert(
            "invalid topic".into(),
            crate::AgentChannelMetadata::default(),
        );
        assert!(crate::AgentOrchestrator::from_snapshot(invalid_metadata).is_err());
    }

    #[test]
    fn empty_channel_survives_its_last_unsubscribe_before_any_post() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 1).unwrap();
        let members = vec![
            AgentId::new("empty-owner").unwrap(),
            AgentId::new("empty-reader").unwrap(),
        ];
        for agent in &members {
            plane
                .launch(
                    format!("launch-{}", agent.as_str()),
                    None,
                    spec(agent.as_str()),
                )
                .unwrap();
        }
        plane
            .subscribe_topic_batch("create-empty-channel", members.clone(), "channel-empty")
            .unwrap();
        for agent in &members {
            plane
                .unsubscribe_topic(format!("leave-{}", agent.as_str()), agent, "channel-empty")
                .unwrap();
        }
        let restored = DurableAgentControlPlane::new(
            std::sync::Arc::new(DurableAgentSupervisor::open(path).unwrap()),
            AgentBudget::default(),
            1,
        )
        .unwrap();
        let before = restored.supervisor.snapshot().unwrap();
        assert!(before.channel_archive_posts.is_empty());
        restored
            .append_topic_post(
                "empty-channel-note",
                "channel-empty",
                None,
                &"9".repeat(64),
                "[Agent channel #channel-empty from main]\nfirst post after all readers left",
            )
            .unwrap();
        let after = restored.supervisor.snapshot().unwrap();
        assert_eq!(after.runs, before.runs);
        assert_eq!(after.channel_archive_posts.len(), 1);
        assert_eq!(
            after.channel_archive_posts[0].member_ids,
            members.into_iter().collect()
        );
    }

    #[test]
    fn silent_topic_storage_survives_recovery_without_mailbox_or_subscription_changes() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 1).unwrap();
        let author = AgentId::new("quiet-author").unwrap();
        let reader = AgentId::new("quiet-reader").unwrap();
        for agent in [&author, &reader] {
            plane
                .launch(
                    format!("launch-{}", agent.as_str()),
                    None,
                    spec(agent.as_str()),
                )
                .unwrap();
            plane
                .subscribe_topic(format!("join-{}", agent.as_str()), agent, "channel-quiet")
                .unwrap();
        }
        plane
            .queue_pending(
                "fill-reader",
                "full-reader-message",
                &reader,
                "full mailbox",
            )
            .unwrap();
        let before = plane.supervisor.snapshot().unwrap();
        let old_bytes = std::fs::read(&path).unwrap();
        assert!(
            !String::from_utf8_lossy(&old_bytes).contains("channel_archive_posts"),
            "empty new field must not alter old checksums"
        );
        let mut author_wake = plane.subscribe_mailbox(&author);
        let mut reader_wake = plane.subscribe_mailbox(&reader);
        let post_id = "c".repeat(64);
        let content = "[Agent channel #channel-quiet from main]\nquiet report 🦀";
        plane
            .append_topic_post("quiet-main", "channel-quiet", None, &post_id, content)
            .unwrap();
        plane
            .append_topic_post("quiet-main", "channel-quiet", None, &post_id, content)
            .unwrap();
        let (after, _, sequences) = plane.supervisor.snapshot_with_channel_history().unwrap();
        assert_eq!(
            after.runs, before.runs,
            "full mailbox does not prevent storage or become a fake receipt"
        );
        assert_eq!(after.events, before.events);
        assert_eq!(after.message_count, before.message_count);
        assert_eq!(after.channel_archive_posts.len(), 1);
        assert_eq!(after.channel_archive_posts[0].member_ids.len(), 2);
        assert!(sequences[&post_id] > 0);
        assert!(author_wake.receiver.try_recv().is_err());
        assert!(reader_wake.receiver.try_recv().is_err());
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            bytes.starts_with(&old_bytes),
            "appending never rewrites historical records/checksums"
        );
        let reopened = DurableAgentSupervisor::open(&path).unwrap();
        assert_eq!(reopened.snapshot().unwrap(), after);
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        plane
            .unsubscribe_topic("quiet-leave-author", &author, "channel-quiet")
            .unwrap();
        let before_denial = std::fs::read(&path).unwrap();
        assert!(
            plane
                .append_topic_post(
                    "quiet-revoked",
                    "channel-quiet",
                    Some(&author),
                    &"d".repeat(64),
                    "[Agent channel #channel-quiet from quiet-author]\nno"
                )
                .is_err()
        );
        assert!(
            plane
                .append_topic_post(
                    "quiet-unknown",
                    "channel-unknown",
                    None,
                    &"e".repeat(64),
                    "[Agent channel #channel-unknown from main]\nno"
                )
                .is_err()
        );
        assert!(
            plane
                .append_topic_post(
                    "quiet-malformed",
                    "channel-quiet",
                    None,
                    &"f".repeat(64),
                    "[Agent channel #channel-quiet from impostor]\nno"
                )
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), before_denial);
        // Archive survival is independent of runs, even though normal production
        // retention currently keeps those runs. No Agent purge feature is implied.
        let mut archive_only = reopened.snapshot().unwrap();
        archive_only.runs.clear();
        archive_only.events.clear();
        let recovered = crate::AgentOrchestrator::from_snapshot(archive_only.clone()).unwrap();
        assert_eq!(
            recovered.snapshot().channel_archive_posts,
            after.channel_archive_posts
        );
        let mut duplicate = archive_only.clone();
        duplicate
            .channel_archive_posts
            .push(duplicate.channel_archive_posts[0].clone());
        assert!(crate::AgentOrchestrator::from_snapshot(duplicate).is_err());
        archive_only.channel_archive_posts[0].member_ids.clear();
        archive_only.channel_archive_posts[0].sender = Some(author);
        assert!(crate::AgentOrchestrator::from_snapshot(archive_only).is_err());
    }

    #[test]
    fn notified_post_archive_and_mailbox_acceptance_are_atomic_and_survive_independent_retention() {
        let plane = tree_plane();
        let author = AgentId::new("archive-author").unwrap();
        let reader = AgentId::new("archive-reader").unwrap();
        for id in [&author, &reader] {
            plane
                .launch(format!("launch-{}", id.as_str()), None, spec(id.as_str()))
                .unwrap();
            plane
                .subscribe_topic(format!("join-{}", id.as_str()), id, "channel-archive")
                .unwrap();
        }
        let mut author_wake = plane.subscribe_mailbox(&author);
        let mut reader_wake = plane.subscribe_mailbox(&reader);
        let main_id = "1".repeat(64);
        let main_body = "[Agent channel #channel-archive from main]\nroot🦀";
        let main_messages = [&author, &reader]
            .into_iter()
            .map(|id| PendingAgentMessageInput {
                message_id: format!("agent-channel:{main_id}:{}:{}", id.as_str(), "a".repeat(64)),
                to: id.clone(),
                content: main_body.into(),
            })
            .collect::<Vec<_>>();
        plane
            .publish_topic_post(
                "archive-main-post",
                "channel-archive",
                None,
                &main_id,
                main_body,
                main_messages.clone(),
            )
            .unwrap();
        assert!(author_wake.receiver.try_recv().is_ok());
        assert!(reader_wake.receiver.try_recv().is_ok());
        let accepted = plane.supervisor.snapshot().unwrap();
        let main_archive = &accepted.channel_archive_posts[0];
        assert_eq!(main_archive.content, main_body);
        assert_eq!(main_archive.delivery.as_ref().unwrap().recipients.len(), 2);
        assert!(
            !main_archive
                .delivery
                .as_ref()
                .unwrap()
                .retained_outgoing_copy
        );
        plane
            .publish_topic_post(
                "archive-main-post",
                "channel-archive",
                None,
                &main_id,
                main_body,
                main_messages,
            )
            .unwrap();
        assert_eq!(plane.supervisor.snapshot().unwrap(), accepted);
        assert!(author_wake.receiver.try_recv().is_err());
        assert!(reader_wake.receiver.try_recv().is_err());
        for id in [&author, &reader] {
            let leased = plane
                .lease_next_pending(format!("lease-{}", id.as_str()), id)
                .unwrap()
                .unwrap();
            plane
                .ack_pending(format!("ack-{}", id.as_str()), id, &leased.message_id)
                .unwrap();
        }
        assert_eq!(
            plane.supervisor.snapshot().unwrap().channel_archive_posts,
            accepted.channel_archive_posts
        );
        let child_id = "2".repeat(64);
        let child_body = format!(
            "[Agent channel #channel-archive from archive-author reply_to={main_id}]\nchild report"
        );
        let child_messages = vec![PendingAgentMessageInput {
            message_id: format!(
                "agent-channel:{child_id}:{}:{}",
                reader.as_str(),
                "b".repeat(64)
            ),
            to: reader.clone(),
            content: child_body.clone(),
        }];
        plane
            .queue_topic_post(
                "archive-child-post",
                "channel-archive",
                &author,
                &child_id,
                &child_body,
                child_messages.clone(),
            )
            .unwrap();
        assert!(
            author_wake.receiver.try_recv().is_err(),
            "the publisher's retained copy is not a notification"
        );
        assert!(reader_wake.receiver.try_recv().is_ok());
        let before_failure = plane.supervisor.snapshot().unwrap();
        assert_eq!(before_failure.channel_archive_posts.len(), 2);
        assert!(
            before_failure.channel_archive_posts[1]
                .delivery
                .as_ref()
                .unwrap()
                .retained_outgoing_copy
        );
        let next_id = "3".repeat(64);
        let full = vec![PendingAgentMessageInput {
            message_id: format!(
                "agent-channel:{next_id}:{}:{}",
                reader.as_str(),
                "c".repeat(64)
            ),
            to: reader.clone(),
            content: child_body.clone(),
        }];
        assert!(
            plane
                .queue_topic_post(
                    "archive-full",
                    "channel-archive",
                    &author,
                    &next_id,
                    &child_body,
                    full
                )
                .is_err()
        );
        assert_eq!(
            plane.supervisor.snapshot().unwrap(),
            before_failure,
            "backpressure must roll back archive, outbox and mailbox together"
        );
        assert!(reader_wake.receiver.try_recv().is_err());
        plane
            .unsubscribe_topic("archive-author-revoke", &author, "channel-archive")
            .unwrap();
        let revoked = plane.supervisor.snapshot().unwrap();
        assert!(
            plane
                .queue_topic_post(
                    "archive-revoked",
                    "channel-archive",
                    &author,
                    &next_id,
                    &child_body,
                    Vec::new()
                )
                .is_err()
        );
        assert_eq!(plane.supervisor.snapshot().unwrap(), revoked);
        let recovered = DurableAgentSupervisor::open(plane.supervisor.journal_path()).unwrap();
        let (mut archive_only, _, archive_sequences) =
            recovered.snapshot_with_channel_history().unwrap();
        assert!(archive_sequences[&main_id] < archive_sequences[&child_id]);
        archive_only.runs.clear();
        archive_only.events.clear();
        assert_eq!(
            crate::AgentOrchestrator::from_snapshot(archive_only.clone())
                .unwrap()
                .snapshot()
                .channel_archive_posts
                .len(),
            2
        );
        for invalid in 0..4 {
            let mut corrupt = archive_only.clone();
            let post = &mut corrupt.channel_archive_posts[1];
            let delivery = post.delivery.as_mut().unwrap();
            match invalid {
                0 => {
                    delivery
                        .recipients
                        .insert(AgentId::new("outside-member").unwrap(), "unrelated".into());
                }
                1 => {
                    delivery.recipients.insert(
                        author.clone(),
                        format!(
                            "agent-channel:{child_id}:{}:{}",
                            author.as_str(),
                            "d".repeat(64)
                        ),
                    );
                }
                2 => {
                    delivery.retained_outgoing_copy = false;
                }
                _ => {
                    delivery
                        .recipients
                        .insert(reader.clone(), "forged-identity".into());
                }
            }
            assert!(crate::AgentOrchestrator::from_snapshot(corrupt).is_err());
        }
    }

    #[test]
    fn retained_topic_posts_are_atomic_and_never_fake_a_delivery_to_the_publisher() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 1).unwrap();
        let sender = AgentId::new("lone-publisher").unwrap();
        let recipient = AgentId::new("post-recipient").unwrap();
        plane
            .launch("post-sender", None, spec(sender.as_str()))
            .unwrap();
        plane
            .launch("post-recipient", None, spec(recipient.as_str()))
            .unwrap();
        plane
            .subscribe_topic("post-join-sender", &sender, "channel-reports")
            .unwrap();
        plane
            .subscribe_topic("post-join-recipient", &recipient, "channel-reports")
            .unwrap();
        let mut sender_wake = plane.subscribe_mailbox(&sender);
        let mut recipient_wake = plane.subscribe_mailbox(&recipient);
        let post_id = "a".repeat(64);
        let body = "[Agent channel #channel-reports from lone-publisher]\nreport";
        plane
            .queue_topic_post(
                "lone-report",
                "channel-reports",
                &sender,
                &post_id,
                body,
                Vec::new(),
            )
            .unwrap();
        plane
            .queue_topic_post(
                "lone-report",
                "channel-reports",
                &sender,
                &post_id,
                body,
                Vec::new(),
            )
            .unwrap();
        assert!(sender_wake.receiver.try_recv().is_err());
        assert!(recipient_wake.receiver.try_recv().is_err());
        assert!(sender_wake.is_current());
        assert!(
            plane
                .lease_next_pending("lone-no-delivery", &sender)
                .unwrap()
                .is_none()
        );
        let snapshot = plane.supervisor.snapshot().unwrap();
        let run = snapshot
            .runs
            .iter()
            .find(|run| run.spec.id == sender)
            .unwrap();
        assert_eq!(run.outbox.len(), 1);
        assert!(run.pending_message_history.is_empty());
        assert!(run.pending_messages.is_empty());
        assert!(
            plane
                .pending_message_status(&sender, &format!("agent-channel:{post_id}:outbox"))
                .unwrap()
                .is_none()
        );
        let restored = DurableAgentControlPlane::new(
            Arc::new(DurableAgentSupervisor::open(&path).unwrap()),
            AgentBudget::default(),
            1,
        )
        .unwrap();
        let (recovered, sequences) = restored
            .supervisor
            .snapshot_with_pending_message_sequences()
            .unwrap();
        assert_eq!(recovered, snapshot);
        assert!(sequences[&sender][&format!("agent-channel:{post_id}:outbox")] > 0);
        // Backpressure rejects both the outgoing copy and the recipient delivery.
        restored
            .queue_pending("fill-post-recipient", "full-recipient", &recipient, "busy")
            .unwrap();
        let next_id = "b".repeat(64);
        let deliveries = vec![PendingAgentMessageInput {
            message_id: format!("agent-channel:{next_id}:recipient"),
            to: recipient.clone(),
            content: body.into(),
        }];
        assert!(
            restored
                .queue_topic_post(
                    "reject-full-post",
                    "channel-reports",
                    &sender,
                    &next_id,
                    body,
                    deliveries.clone()
                )
                .is_err()
        );
        assert_eq!(
            restored
                .supervisor
                .snapshot()
                .unwrap()
                .runs
                .iter()
                .find(|run| run.spec.id == sender)
                .unwrap()
                .outbox
                .len(),
            1
        );
        assert!(
            restored
                .pending_message_status(&recipient, &deliveries[0].message_id)
                .unwrap()
                .is_none()
        );
        restored
            .unsubscribe_topic("revoke-publisher", &sender, "channel-reports")
            .unwrap();
        assert!(
            restored
                .queue_topic_post(
                    "reject-revoked-post",
                    "channel-reports",
                    &sender,
                    &next_id,
                    body,
                    Vec::new()
                )
                .is_err()
        );
        assert_eq!(
            restored
                .supervisor
                .snapshot()
                .unwrap()
                .runs
                .iter()
                .find(|run| run.spec.id == sender)
                .unwrap()
                .outbox
                .len(),
            1
        );
    }

    #[test]
    fn topic_membership_survives_restart_and_revocation_blocks_atomic_publish() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 1).unwrap();
        let id = |name: &str| AgentId::new(name).unwrap();
        let root = id("channel-root");
        let a = id("channel-a");
        let b = id("channel-b");
        plane
            .launch("channel-launch-root", None, spec(root.as_str()))
            .unwrap();
        plane
            .launch("channel-launch-a", Some(&root), spec(a.as_str()))
            .unwrap();
        plane
            .launch("channel-launch-b", Some(&root), spec(b.as_str()))
            .unwrap();
        for target in [&root, &a, &b] {
            assert!(
                plane
                    .subscribe_topic(format!("join:{}", target.as_str()), target, "design")
                    .unwrap()
            );
        }
        assert_eq!(
            plane.topic_subscribers("design").unwrap(),
            vec![a.clone(), b.clone(), root.clone()]
        );
        let restored = DurableAgentControlPlane::new(
            Arc::new(DurableAgentSupervisor::open(path).unwrap()),
            AgentBudget::default(),
            1,
        )
        .unwrap();
        assert_eq!(
            restored.topic_subscribers("design").unwrap(),
            vec![a.clone(), b.clone(), root.clone()]
        );

        let first = vec![
            PendingAgentMessageInput {
                message_id: "topic-a-1".into(),
                to: a.clone(),
                content: "[channel:design] review".into(),
            },
            PendingAgentMessageInput {
                message_id: "topic-b-1".into(),
                to: b.clone(),
                content: "[channel:design] review".into(),
            },
        ];
        restored
            .queue_topic_batch("topic-post-1", "design", Some(&root), first)
            .unwrap();
        restored.unsubscribe_topic("leave-b", &b, "design").unwrap();
        let second = vec![
            PendingAgentMessageInput {
                message_id: "topic-a-2".into(),
                to: a.clone(),
                content: "[channel:design] follow-up".into(),
            },
            PendingAgentMessageInput {
                message_id: "topic-b-2".into(),
                to: b.clone(),
                content: "[channel:design] follow-up".into(),
            },
        ];
        assert!(
            restored
                .queue_topic_batch("topic-post-2", "design", Some(&root), second)
                .is_err()
        );
        assert!(
            restored
                .pending_message_status(&a, "topic-a-2")
                .unwrap()
                .is_none(),
            "membership revocation must reject the whole publish"
        );
        assert!(
            restored
                .pending_message_status(&b, "topic-b-2")
                .unwrap()
                .is_none()
        );
    }

    /// 取消必须级联到后代：内存版 `AgentControlPlane::cancel` 本来就会，持久版曾经只取消自己，
    /// 导致后代在日志里仍是 Running、它们的取消令牌也不会被触发，继续消耗 token 与费用。
    #[test]
    fn cancel_cascades_to_descendants_but_leaves_finished_siblings_and_unrelated_alone() {
        let plane = tree_plane();
        build_tree(&plane); // root ─ a ─ (a1 ─ a1x, a2) ; root ─ b ─ b1
        let id = |name: &str| AgentId::new(name).unwrap();
        // b 已经完成：级联取消 root 时不能把它改成 Cancelled。
        plane
            .supervisor
            .commit("finish-b", "test", |o| o.mark_finished(&id("b")))
            .unwrap();

        let cancelled = plane.cancel_subtree("cancel-a", &id("a")).unwrap();
        let mut cancelled_ids: Vec<_> = cancelled.iter().map(|x| x.as_str().to_string()).collect();
        cancelled_ids.sort();
        assert_eq!(cancelled_ids, vec!["a", "a1", "a1x", "a2"]);
        for name in ["a", "a1", "a1x", "a2"] {
            assert_eq!(
                plane.snapshot(&id(name)).unwrap().state,
                ControlAgentState::Cancelled,
                "{name}"
            );
        }
        // 兄弟、祖先、其他分支不受影响。
        for name in ["root", "b1"] {
            assert_ne!(
                plane.snapshot(&id(name)).unwrap().state,
                ControlAgentState::Cancelled,
                "{name}"
            );
        }
        assert_eq!(
            plane.snapshot(&id("b")).unwrap().state,
            ControlAgentState::Completed
        );
    }

    /// 记录一个已知的事实：单独的 `cancel` **不会**级联，后代仍在运行。
    /// 这个测试存在的目的是让"为什么要有 `cancel_subtree`"有据可查，也防止有人把两者合并时悄悄改变语义。
    fn plane_with_limit(limit: Option<usize>) -> DurableAgentControlPlane {
        DurableAgentControlPlane::new(
            temp_supervisor(),
            AgentBudget {
                max_depth: 6,
                max_concurrent_children: 8,
                ..AgentBudget::default()
            },
            1,
        )
        .unwrap()
        .with_max_active_agents(limit)
    }

    /// 默认不限制：行为必须与引入这个字段之前完全一致。
    #[test]
    fn session_active_agent_cap_is_off_by_default() {
        let plane = plane_with_limit(None);
        assert_eq!(plane.max_active_agents(), None);
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.launch("l-root", None, spec("root")).unwrap();
        for n in 0..8 {
            plane
                .launch(format!("l-k{n}"), Some(&id("root")), spec(&format!("k{n}")))
                .unwrap();
        }
        // 每个父 8 个的限制仍然生效（既有行为）。
        assert!(plane.launch("l-k8", Some(&id("root")), spec("k8")).is_err());
        // `Some(0)` 当作不限制，而不是"一个都不许"。
        assert_eq!(plane_with_limit(Some(0)).max_active_agents(), None);
    }

    #[test]
    fn session_active_agent_cap_bounds_the_whole_tree_not_just_one_parent() {
        let plane = plane_with_limit(Some(4));
        let id = |name: &str| AgentId::new(name).unwrap();
        // root、a、b 在一棵树里，c 是另一个根：合计 4 个存活，没有任何一个父超过每父上限。
        plane.launch("l-root", None, spec("root")).unwrap();
        plane.launch("l-a", Some(&id("root")), spec("a")).unwrap();
        plane.launch("l-b", Some(&id("root")), spec("b")).unwrap();
        plane.launch("l-c", None, spec("c")).unwrap();
        let err = plane.launch("l-d", Some(&id("a")), spec("d")).unwrap_err();
        assert!(
            err.to_string()
                .contains("session active agent budget exhausted"),
            "{err}"
        );
        let err = plane.launch("l-e", None, spec("e")).unwrap_err();
        assert!(
            err.to_string()
                .contains("session active agent budget exhausted"),
            "{err}"
        );
    }

    /// 只数**存活**的 agent：进入终态后名额就释放，否则长会话里总上限会被已结束的 agent 永久占满。
    #[test]
    fn session_active_agent_cap_frees_slots_when_agents_finish_or_are_cancelled() {
        let plane = plane_with_limit(Some(2));
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.launch("l-root", None, spec("root")).unwrap();
        plane.launch("l-a", Some(&id("root")), spec("a")).unwrap();
        assert!(
            plane.launch("l-b", Some(&id("root")), spec("b")).is_err(),
            "full"
        );
        plane
            .supervisor
            .commit("finish-a", "test", |o| o.mark_finished(&id("a")))
            .unwrap();
        plane.launch("l-b", Some(&id("root")), spec("b")).unwrap();
        assert!(
            plane.launch("l-c", Some(&id("root")), spec("c")).is_err(),
            "full again"
        );
        plane.cancel_subtree("cancel-b", &id("b")).unwrap();
        plane.launch("l-c", Some(&id("root")), spec("c")).unwrap();
    }

    #[test]
    fn plain_cancel_does_not_cascade_which_is_why_cancel_subtree_exists() {
        let plane = tree_plane();
        build_tree(&plane);
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.cancel("cancel-only-a", &id("a")).unwrap();
        assert_eq!(
            plane.snapshot(&id("a")).unwrap().state,
            ControlAgentState::Cancelled
        );
        assert_ne!(
            plane.snapshot(&id("a1")).unwrap().state,
            ControlAgentState::Cancelled,
            "plain cancel leaves descendants running; use cancel_subtree"
        );
    }

    #[test]
    fn cancel_subtree_is_idempotent_and_skips_already_terminal_descendants() {
        let plane = tree_plane();
        build_tree(&plane);
        let id = |name: &str| AgentId::new(name).unwrap();
        plane
            .supervisor
            .commit("finish-a2", "test", |o| o.mark_finished(&id("a2")))
            .unwrap();
        let first = plane.cancel_subtree("cancel-1", &id("a")).unwrap();
        assert!(
            !first.iter().any(|x| x.as_str() == "a2"),
            "a2 was already finished: {first:?}"
        );
        assert_eq!(
            plane.snapshot(&id("a2")).unwrap().state,
            ControlAgentState::Completed
        );
        // 再取消一次：不报错，也没有新的取消。
        let second = plane.cancel_subtree("cancel-2", &id("a")).unwrap();
        assert!(second.is_empty(), "{second:?}");
        // 同一个 event id 重放（崩溃后重试）：不报错。
        assert!(plane.cancel_subtree("cancel-1", &id("a")).is_ok());
    }

    #[test]
    fn cancel_subtree_of_an_unknown_agent_is_an_error_not_a_noop() {
        let plane = tree_plane();
        build_tree(&plane);
        assert!(
            plane
                .cancel_subtree("cancel-x", &AgentId::new("ghost").unwrap())
                .is_err()
        );
    }

    #[test]
    fn list_descendants_returns_only_the_callers_subtree_never_siblings_or_ancestors() {
        let plane = tree_plane();
        build_tree(&plane);
        let id = |name: &str| AgentId::new(name).unwrap();

        // a 只能看到自己的后代 a1、a2、a1x；看不到兄弟 b、b1，也看不到祖先 root。
        let seen_by_a = plane.list_descendants(Some(&id("a"))).unwrap();
        assert_eq!(
            ids(&seen_by_a),
            vec!["a1", "a2", "a1x"],
            "ordered by depth then id"
        );
        assert!(!ids(&seen_by_a).contains(&"b"));
        assert!(!ids(&seen_by_a).contains(&"b1"));
        assert!(!ids(&seen_by_a).contains(&"root"));
        assert!(
            !ids(&seen_by_a).contains(&"a"),
            "the caller is never in its own result"
        );

        // 叶子没有后代。
        assert!(plane.list_descendants(Some(&id("a1x"))).unwrap().is_empty());
        // b 只能看到 b1。
        assert_eq!(
            ids(&plane.list_descendants(Some(&id("b"))).unwrap()),
            vec!["b1"]
        );

        // 主会话（caller=None）看到全部 agent，包括 root 本身。
        let all = plane.list_descendants(None).unwrap();
        assert_eq!(all.len(), 7);
        assert!(ids(&all).contains(&"root"));
    }

    #[test]
    fn list_descendants_reports_metadata_only() {
        let plane = tree_plane();
        build_tree(&plane);
        let id = |name: &str| AgentId::new(name).unwrap();
        let items = plane.list_descendants(Some(&id("root"))).unwrap();
        let a = items.iter().find(|item| item.id.as_str() == "a").unwrap();
        assert_eq!(a.parent.as_ref().map(AgentId::as_str), Some("root"));
        assert_eq!(a.role, "worker");
        assert_eq!(a.depth, 1);
        assert!(a.background);
        // 结构体里根本没有 prompt / output / 消息字段。这里给 a 一个独特的提示词，
        // 再确认它不会出现在返回值里（角色名 "worker" 是合法的元数据，所以不能拿它当探针）。
        let secret_prompt = "UNIQUE-PROMPT-BODY-9f3a";
        let plane = tree_plane();
        let mut leaky = spec("leaky");
        leaky.prompt = secret_prompt.to_string();
        plane.launch("l-root2", None, spec("root2")).unwrap();
        plane
            .launch("l-leaky", Some(&AgentId::new("root2").unwrap()), leaky)
            .unwrap();
        let listed = plane
            .list_descendants(Some(&AgentId::new("root2").unwrap()))
            .unwrap();
        assert_eq!(listed.len(), 1);
        assert!(!format!("{listed:?}").contains(secret_prompt), "{listed:?}");
    }

    #[test]
    fn list_descendants_for_an_unknown_caller_is_empty_not_everything() {
        let plane = tree_plane();
        build_tree(&plane);
        // 调用者 id 不在日志里：必须返回空，**不能**退化成"返回全部"，否则一个伪造的身份就能看到整棵树。
        let stranger = AgentId::new("not-in-the-journal").unwrap();
        assert!(plane.list_descendants(Some(&stranger)).unwrap().is_empty());
    }

    #[test]
    fn descendants_of_survives_a_corrupted_parent_cycle_without_looping_or_duplicating() {
        // 先用真实代码生成一份合法快照，再只改 `control_parent`，把 x、y 改成互为父子（环）。
        // 不手工构造 `AgentRun`：它有大量字段且 `deny_unknown_fields`，手写容易与真实结构漂移。
        let plane = tree_plane();
        plane.launch("l-x", None, spec("x")).unwrap();
        plane
            .launch("l-y", Some(&AgentId::new("x").unwrap()), spec("y"))
            .unwrap();
        let mut snapshot = plane.supervisor.snapshot().unwrap();
        for run in &mut snapshot.runs {
            run.control_parent = Some(
                AgentId::new(if run.spec.id.as_str() == "x" {
                    "y"
                } else {
                    "x"
                })
                .unwrap(),
            );
        }
        assert!(
            snapshot.runs.iter().all(|run| run.control_parent.is_some()),
            "now a pure cycle"
        );
        let caller = AgentId::new("x").unwrap();
        let found = descendants_of(&snapshot, Some(&caller));
        assert_eq!(
            ids(&found),
            vec!["y"],
            "each agent at most once, never the caller itself"
        );
    }

    #[test]
    fn durable_mailbox_is_bounded_and_deduplicated_across_restart() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 1).unwrap();
        let root = AgentId::new("root").unwrap();
        let child = AgentId::new("child").unwrap();
        plane.launch("launch-root", None, spec("root")).unwrap();
        plane
            .launch("launch-child", Some(&root), spec("child"))
            .unwrap();
        let message = ControlMessage {
            id: "message-1".to_string(),
            from: root,
            to: child,
            content: "continue".to_string(),
            message_type: crate::MessageType::TaskAssignment,
        };
        plane
            .queue_message("queue-message-1", message.clone())
            .unwrap();
        assert!(
            plane
                .queue_message("queue-message-duplicate", message)
                .is_err()
        );
    }

    #[test]
    fn recursive_lineage_budget_cannot_be_reset_by_child_agents() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(
            supervisor,
            AgentBudget {
                max_depth: 2,
                max_concurrent_children: 2,
                max_tokens: 10,
                max_cost_usd: 1.0,
                max_wall_time: Duration::from_secs(60),
            },
            4,
        )
        .unwrap();
        let root = AgentId::new("root").unwrap();
        let child = AgentId::new("child").unwrap();
        plane.launch("launch-root", None, spec("root")).unwrap();
        plane
            .launch("launch-child", Some(&root), spec("child"))
            .unwrap();

        plane.charge("charge-root", &root, 6, 0.60).unwrap();
        let error = plane.charge("charge-child", &child, 5, 0.50).unwrap_err();
        assert!(error.to_string().contains("budget exhausted"));
        assert_eq!(plane.snapshot(&root).unwrap().tokens_used, 6);
        assert_eq!(plane.snapshot(&child).unwrap().tokens_used, 0);
    }

    #[test]
    fn lineage_reservations_prevent_concurrent_child_oversell_and_reconcile_usage() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(
            supervisor,
            AgentBudget {
                max_depth: 2,
                max_concurrent_children: 2,
                max_tokens: 10,
                max_cost_usd: 1.0,
                max_wall_time: Duration::from_secs(60),
            },
            4,
        )
        .unwrap();
        let root = AgentId::new("root").unwrap();
        let child = AgentId::new("child").unwrap();
        plane.launch("launch-root", None, spec("root")).unwrap();
        plane
            .launch("launch-child", Some(&root), spec("child"))
            .unwrap();

        plane
            .reserve("reserve-root", "request-root", &root, 8, 0.80)
            .unwrap();
        assert_eq!(plane.availability(&child).unwrap().remaining_tokens, 2);
        assert!(
            plane
                .reserve("reserve-child", "request-child", &child, 3, 0.30)
                .is_err()
        );
        plane
            .reconcile_reservation("reconcile-root", "request-root", &root, 4, 0.40)
            .unwrap();
        assert_eq!(plane.snapshot(&root).unwrap().tokens_used, 4);
        assert_eq!(plane.availability(&child).unwrap().remaining_tokens, 6);
    }

    #[test]
    fn reconcile_over_budget_keeps_the_work_and_blocks_only_new_requests() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(
            supervisor,
            AgentBudget {
                max_depth: 1,
                max_concurrent_children: 1,
                max_tokens: 100,
                max_cost_usd: 1.0,
                max_wall_time: Duration::from_secs(60),
            },
            4,
        )
        .unwrap();
        let agent = AgentId::new("worker").unwrap();
        plane.launch("launch", None, spec("worker")).unwrap();
        plane
            .reserve("reserve", "request-1", &agent, 90, 0.10)
            .unwrap();

        // 实际用量 150 > 上限 100：对账不再报错，而是记账并标记超预算。
        let outcome = plane
            .reconcile_reservation("reconcile", "request-1", &agent, 150, 0.10)
            .expect("an already-spent request must be accounted, not rejected");
        assert!(outcome.over_budget);
        assert_eq!(plane.snapshot(&agent).unwrap().tokens_used, 150);
        // 预留已释放，用量如实累计；之后的新请求被 reserve 拒绝。
        assert_eq!(plane.availability(&agent).unwrap().remaining_tokens, 0);
        assert!(
            plane
                .reserve("reserve-2", "request-2", &agent, 1, 0.0)
                .is_err()
        );
    }

    #[test]
    fn reconcile_within_budget_is_not_flagged() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 4).unwrap();
        let agent = AgentId::new("worker").unwrap();
        plane.launch("launch", None, spec("worker")).unwrap();
        plane
            .reserve("reserve", "request-1", &agent, 1_000, 0.0)
            .unwrap();
        let outcome = plane
            .reconcile_reservation("reconcile", "request-1", &agent, 400, 0.0)
            .unwrap();
        assert!(!outcome.over_budget);
        assert_eq!(plane.snapshot(&agent).unwrap().tokens_used, 400);
    }

    #[test]
    fn pending_delivery_replays_after_restart_until_durable_ack() {
        let supervisor = temp_supervisor();
        let path = supervisor.journal_path().to_path_buf();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 2).unwrap();
        let root = AgentId::new("root").unwrap();
        let child = AgentId::new("child").unwrap();
        plane.launch("launch-root", None, spec("root")).unwrap();
        plane
            .launch("launch-child", Some(&root), spec("child"))
            .unwrap();
        plane
            .queue_pending("queue-message", "message-1", &child, "continue")
            .unwrap();
        let first = plane
            .lease_next_pending("lease-first", &child)
            .unwrap()
            .unwrap();
        assert_eq!(first.message_id, "message-1");
        assert_eq!(first.attempt, 1);
        drop(plane);

        let restored = DurableAgentControlPlane::with_defaults(Arc::new(
            DurableAgentSupervisor::open(path).unwrap(),
        ));
        let replay = restored
            .lease_next_pending("lease-replay", &child)
            .unwrap()
            .unwrap();
        assert_eq!(replay.message_id, "message-1");
        assert_eq!(replay.attempt, 2);
        restored
            .ack_pending("ack-message", &child, replay.message_id)
            .unwrap();
        assert!(
            restored
                .lease_next_pending("lease-after-ack", &child)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn pending_message_receipt_tracks_attempts_and_ack_without_returning_body() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 2).unwrap();
        let root = AgentId::new("receipt-root").unwrap();
        let child = AgentId::new("receipt-child").unwrap();
        plane
            .launch("receipt-launch-root", None, spec("receipt-root"))
            .unwrap();
        plane
            .launch("receipt-launch-child", Some(&root), spec("receipt-child"))
            .unwrap();
        plane
            .queue_pending("receipt-queue", "receipt-message-1", &child, "private body")
            .unwrap();

        let queued = plane
            .pending_message_status(&child, "receipt-message-1")
            .unwrap()
            .unwrap();
        assert_eq!(queued.delivery_attempts, 0);
        assert!(queued.acked_at_ms.is_none());
        assert!(!format!("{queued:?}").contains("private body"));

        let premature_ack = plane.ack_pending("receipt-premature-ack", &child, "receipt-message-1");
        assert!(
            premature_ack.is_err(),
            "a queued-only message must not report successful delivery"
        );
        let still_queued = plane
            .pending_message_status(&child, "receipt-message-1")
            .unwrap()
            .unwrap();
        assert_eq!(still_queued.delivery_attempts, 0);
        assert!(still_queued.acked_at_ms.is_none());

        let lease = plane
            .lease_next_pending("receipt-lease", &child)
            .unwrap()
            .unwrap();
        assert_eq!(lease.attempt, 1);
        let leased = plane
            .pending_message_status(&child, "receipt-message-1")
            .unwrap()
            .unwrap();
        assert_eq!(leased.delivery_attempts, 1);
        assert!(leased.leased_at_ms.is_some());
        plane
            .ack_pending("receipt-ack", &child, "receipt-message-1")
            .unwrap();

        let acknowledged = plane
            .pending_message_status(&child, "receipt-message-1")
            .unwrap()
            .unwrap();
        assert!(acknowledged.acked_at_ms.is_some());
        assert!(
            plane
                .pending_message_status(&child, "unknown-message")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn receipt_ack_wakes_observers_without_replacing_or_notifying_worker_mailbox() {
        let supervisor = temp_supervisor();
        let plane =
            Arc::new(DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 2).unwrap());
        let child = AgentId::new("receipt-wake-child").unwrap();
        plane
            .launch("receipt-wake-launch", None, spec("receipt-wake-child"))
            .unwrap();
        let mut worker_mailbox = plane.subscribe_mailbox(&child);
        plane
            .queue_pending("receipt-wake-queue", "receipt-wake-message", &child, "body")
            .unwrap();
        assert!(worker_mailbox.wait_timeout(Duration::from_millis(20)));
        plane
            .lease_next_pending("receipt-wake-lease", &child)
            .unwrap()
            .unwrap();

        let observed_revision = plane.receipt_revision();
        let plane_for_ack = plane.clone();
        let child_for_ack = child.clone();
        let ack = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            plane_for_ack
                .ack_pending("receipt-wake-ack", &child_for_ack, "receipt-wake-message")
                .unwrap();
        });
        assert!(plane.wait_for_receipt_change(observed_revision, Duration::from_secs(1)));
        ack.join().unwrap();
        assert!(
            worker_mailbox.is_current(),
            "receipt observers must not replace the worker mailbox slot"
        );
        assert!(
            !worker_mailbox.wait_timeout(Duration::from_millis(20)),
            "an ack must not emit a worker mailbox wake"
        );

        let observed_before_ack = plane.receipt_revision();
        plane
            .ack_pending("receipt-wake-ack-replay", &child, "receipt-wake-message")
            .unwrap();
        assert!(
            plane.wait_for_receipt_change(observed_before_ack, Duration::ZERO),
            "an ack between status read and wait must not be lost"
        );
    }

    #[test]
    fn mailbox_wake_is_bounded_and_durable_queue_remains_authoritative() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 1).unwrap();
        let child = AgentId::new("child").unwrap();
        plane.launch("launch-child", None, spec("child")).unwrap();
        let mut subscription = plane.subscribe_mailbox(&child);

        plane
            .queue_pending("queue-message", "message-1", &child, "continue")
            .unwrap();
        plane.mailbox_wakes.notify(&child);

        assert!(subscription.wait_timeout(Duration::from_millis(25)));
        assert!(!subscription.wait_timeout(Duration::from_millis(10)));
        assert_eq!(
            plane
                .lease_next_pending("lease-message", &child)
                .unwrap()
                .unwrap()
                .message_id,
            "message-1"
        );
        assert_eq!(
            plane
                .queue_pending("queue-over-capacity", "message-2", &child, "blocked")
                .unwrap_err(),
            AgentError::TimedOut
        );
    }

    #[test]
    fn durable_scan_recovers_notification_sent_before_subscription() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 2).unwrap();
        let child = AgentId::new("child").unwrap();
        plane.launch("launch-child", None, spec("child")).unwrap();
        plane
            .queue_pending("queue-message", "message-1", &child, "continue")
            .unwrap();

        let mut subscription = plane.subscribe_mailbox(&child);
        assert!(!subscription.wait_timeout(Duration::from_millis(10)));
        assert_eq!(
            plane
                .lease_next_pending("lease-message", &child)
                .unwrap()
                .unwrap()
                .message_id,
            "message-1"
        );
    }

    #[test]
    fn replacement_subscription_invalidates_old_worker_generation() {
        let supervisor = temp_supervisor();
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 2).unwrap();
        let child = AgentId::new("child").unwrap();
        plane.launch("launch-child", None, spec("child")).unwrap();
        let mut old = plane.subscribe_mailbox(&child);
        let old_generation = old.generation();
        let mut current = plane.subscribe_mailbox(&child);

        assert!(current.generation() > old_generation);
        assert!(!old.is_current());
        assert!(!old.wait_timeout(Duration::from_millis(10)));
        plane
            .queue_pending("queue-message", "message-1", &child, "continue")
            .unwrap();
        assert!(current.wait_timeout(Duration::from_millis(25)));
    }
}
