//! 子 agent 真实 query 执行，对齐 TS `runAgent` / `runAsyncAgentLifecycle`。
//!
//! 后台路径在独立线程中跑 `RealCoreBackend` 查询循环，完成后写入 task output、
//! 更新 `TaskManager` 与 `AgentOrchestrator`；前台路径同步跑完并返回 `completed`。

use crate::command::{AgentCapabilityPolicy, CliContext};
use crate::error::CliError;
use crate::runtime::build_http_provider;
use poem_agent::{AgentId, AgentSpec, DurableAgentControlPlane, DurableAgentSupervisor};
use poem_api::token_estimator::TokenEstimator;
use poem_config::CustomizationSurface;
use poem_core::{CancellationToken, QueryControl};
use poem_i18n::{t, t_with_params};
use poem_protocol::{ContentBlock, Message, MessageRole, QueryEvent, SessionId};
use poem_session::{FileSessionStore, SessionStore, Transcript};
use poem_task::{TaskId, TaskManager, TaskOutputDiskStore};
use poem_telemetry::propagation;
use poem_telemetry::{runtime_metrics, trace_context::TraceContext};
use poem_tools::ToolError;
use poem_tools::additional_tools::{
    AgentFinalizeMetadata, AgentLaunchOutput, AgentLaunchRequest, AgentRuntime,
    AgentSubagentContextInput, OrchestratorSendMessageAgentRuntime,
    SendMessageAgentInvocationResult, SendMessageAgentRequest, SendMessageAgentRuntime,
    SendMessageAgentRuntimeResult, finalize_agent_tool_like_ts, plan_agent_subagent_context,
};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// 子 agent 查询执行边界（便于测试注入 mock provider 路径）。
pub struct SubagentQueryExecutor {
    run: Arc<
        dyn Fn(
                &CliContext,
                SessionId,
                &str,
                Vec<Message>,
                Option<TraceContext>,
                QueryControl,
                Option<Arc<dyn Fn(&QueryEvent) + Send + Sync>>,
            ) -> Result<(Vec<QueryEvent>, Vec<Message>), CliError>
            + Send
            + Sync,
    >,
}

impl SubagentQueryExecutor {
    /// 使用 CLI 真实 core 查询构造执行器。
    pub fn from_cli_core() -> Self {
        Self::from_cli_core_with_callback(None)
    }

    pub fn from_cli_core_with_callback(
        event_callback: Option<Arc<dyn Fn(&QueryEvent) + Send + Sync>>,
    ) -> Self {
        Self::from_cli_core_with_callbacks(event_callback, None)
    }

    pub fn from_cli_core_with_agent_callback(
        event_callback: Option<Arc<dyn Fn(&QueryEvent) + Send + Sync>>,
        agent_event_callback: Option<Arc<dyn Fn(&str, &QueryEvent) + Send + Sync>>,
    ) -> Self {
        Self::from_cli_core_with_callbacks(event_callback, agent_event_callback)
    }

    fn from_cli_core_with_callbacks(
        event_callback: Option<Arc<dyn Fn(&QueryEvent) + Send + Sync>>,
        agent_event_callback: Option<Arc<dyn Fn(&str, &QueryEvent) + Send + Sync>>,
    ) -> Self {
        let configured_callback = event_callback.clone();
        let configured_agent_callback = agent_event_callback.clone();
        Self {
            run: Arc::new(
                move |context: &CliContext,
                      session_id: SessionId,
                      prompt: &str,
                      mut history: Vec<Message>,
                      trace_context: Option<TraceContext>,
                      control: QueryControl,
                      callback: Option<Arc<dyn Fn(&QueryEvent) + Send + Sync>>| {
                    let provider =
                        build_http_provider(context).ok_or_else(|| CliError::Config {
                            reason: t("cli.subagentMissingApiConfig").to_string(),
                        })?;
                    let provider = crate::prompt_operation::OperationProvider {
                        delegate: provider,
                        operation: crate::prompt_operation::PromptOperation::AgentLaunch {
                            fork: context.agent_is_fork,
                            background: context.agent_is_background,
                        },
                        configured_review_effort: None,
                    };
                    let configured = configured_callback.clone();
                    let callback = if callback.is_some() || configured.is_some() {
                        Some(Arc::new(move |event: &QueryEvent| {
                            if let Some(callback) = &callback {
                                callback(event);
                            }
                            if let Some(configured) = &configured {
                                configured(event);
                            }
                        })
                            as Arc<dyn Fn(&QueryEvent) + Send + Sync>)
                    } else {
                        None
                    };
                    let agent_name = context.agent_worker_name.clone();
                    let callback = if configured_agent_callback.is_some() || callback.is_some() {
                        let configured_agent_callback = configured_agent_callback.clone();
                        Some(Arc::new(move |event: &QueryEvent| {
                            if let Some(callback) = callback.as_ref() {
                                callback(event);
                            }
                            if let (Some(agent_callback), Some(agent_name)) =
                                (configured_agent_callback.as_ref(), agent_name.as_deref())
                            {
                                agent_callback(agent_name, event);
                            }
                        })
                            as Arc<dyn Fn(&QueryEvent) + Send + Sync>)
                    } else {
                        None
                    };
                    // 子智能体必须拿到父/子上下文已连接的 MCP provider lease。
                    // 之前这里固定传入空 map，导致 builtin-mcp-* 智能体只能
                    // 生成说明文字，永远不会看到或调用真实 MCP 工具。
                    let mcp_provider_leases = context
                        .mcp_runtime
                        .lock()
                        .map_err(|_| CliError::Config {
                            reason: t("cli.agentRuntime.mcpRuntimeLockPoisoned"),
                        })?
                        .provider_leases(context);
                    let callback = callback.unwrap_or_else(|| {
                        Arc::new(|_event: &QueryEvent| {}) as Arc<dyn Fn(&QueryEvent) + Send + Sync>
                    });
                    let mut sink = CallbackEventSink { callback };
                    let events =
                        crate::runtime::run_core_query_with_provider_history_sink_control_content_session_and_mcp_providers_with_trace(
                            context, prompt, Vec::new(), Vec::new(), &mut history, provider,
                            None, None, None, &mut sink, control, Some(session_id),
                            mcp_provider_leases, false, trace_context,
                        )?;
                    Ok((events, history))
                },
            ),
        }
    }

    /// 执行一轮子 agent 查询。
    pub fn run_query(
        &self,
        context: &CliContext,
        session_id: SessionId,
        prompt: &str,
        history: Vec<Message>,
        trace_context: Option<TraceContext>,
        control: QueryControl,
    ) -> Result<(Vec<QueryEvent>, Vec<Message>), CliError> {
        (self.run)(
            context,
            session_id,
            prompt,
            history,
            trace_context,
            control,
            None,
        )
    }

    pub fn run_query_with_callback(
        &self,
        context: &CliContext,
        session_id: SessionId,
        prompt: &str,
        history: Vec<Message>,
        trace_context: Option<TraceContext>,
        control: QueryControl,
        callback: Arc<dyn Fn(&QueryEvent) + Send + Sync>,
    ) -> Result<(Vec<QueryEvent>, Vec<Message>), CliError> {
        (self.run)(
            context,
            session_id,
            prompt,
            history,
            trace_context,
            control,
            Some(callback),
        )
    }
}

struct CallbackEventSink {
    callback: Arc<dyn Fn(&QueryEvent) + Send + Sync>,
}

impl poem_core::EventSink for CallbackEventSink {
    fn emit(&mut self, event: QueryEvent) -> bool {
        (self.callback)(&event);
        true
    }
}

struct AgentQueryRound {
    output: serde_json::Value,
    history: Vec<Message>,
    usage: AgentUsage,
}

/// 子智能体的预算用量。
///
/// `input_tokens` 是**新增上下文**，不是每一轮请求的输入之和：每个模型步骤都会把完整历史
/// 重发一遍，把这些重发的历史逐轮累加会把同一份上下文重复计费几十次（真实会话里 6 个
/// 子智能体按旧口径各自累计 240 万～997 万 token，而实际新增上下文只有 12～23 万），
/// 导致预算被误判为耗尽。这里按「上下文高水位的增量」计：首轮计入全部输入，之后每轮只计
/// 比上一轮多出来的部分。上下文被压缩而变小时不计负数，也不重复计入压缩后的整段历史。
#[derive(Debug, Clone, Copy, Default)]
struct AgentUsage {
    input_tokens: u64,
    output_tokens: u64,
    /// 上一轮请求的输入规模，用来计算下一轮的增量；不参与对外的合计。
    last_request_input: u64,
}

impl AgentUsage {
    /// 记录一次模型请求的用量。
    fn record_request(&mut self, request_input: u64, output: u64) {
        let new_context = if self.last_request_input == 0 {
            request_input
        } else {
            request_input.saturating_sub(self.last_request_input)
        };
        self.input_tokens = self.input_tokens.saturating_add(new_context);
        self.output_tokens = self.output_tokens.saturating_add(output);
        self.last_request_input = request_input;
    }

    fn total_tokens(self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    fn cost_usd(self, context: &CliContext) -> f64 {
        let api = &context.runtime_config.project.api;
        let input = api.input_price_per_million.unwrap_or(0.0);
        let output = api.output_price_per_million.unwrap_or(0.0);
        ((self.input_tokens as f64 * input) + (self.output_tokens as f64 * output)) / 1_000_000.0
    }

    /// 合并相邻两轮的用量。每一轮独立对账；被 `SendMessage` 唤醒的后续轮次，其首个请求会把
    /// 恢复出来的整段历史重新发送一遍，这一份历史按该轮的新上下文计入一次（保守口径），
    /// 但不会像旧口径那样每个模型步骤都重复计一次。
    fn saturating_add(self, other: Self) -> Self {
        Self {
            input_tokens: self.input_tokens.saturating_add(other.input_tokens),
            output_tokens: self.output_tokens.saturating_add(other.output_tokens),
            last_request_input: other.last_request_input,
        }
    }
}

struct AgentDeadlineGuard {
    completed: Option<std::sync::mpsc::Sender<()>>,
}

struct AgentBudgetReservationLease {
    id: String,
}

struct AgentBudgetRoundGuard<'a> {
    plane: Option<&'a DurableAgentControlPlane>,
    agent: &'a AgentId,
    reservation: Option<&'a AgentBudgetReservationLease>,
    reconciled: bool,
}
impl Drop for AgentBudgetRoundGuard<'_> {
    fn drop(&mut self) {
        if !self.reconciled
            && let (Some(plane), Some(reservation)) = (self.plane, self.reservation)
        {
            release_agent_query_budget(plane, self.agent, reservation);
        }
    }
}

fn reserve_agent_query_budget(
    control_plane: &DurableAgentControlPlane,
    context: &CliContext,
    agent_id: &AgentId,
    history: &[Message],
    prompt: &str,
    query_control: QueryControl,
) -> Result<(QueryControl, AgentBudgetReservationLease), CliError> {
    let mut messages = history.to_vec();
    messages.push(Message::text(MessageRole::User, prompt));
    let estimator = TokenEstimator::default_estimator();
    let estimated_input = estimator
        .estimate_messages(&messages)
        .saturating_mul(5)
        .saturating_div(4)
        .saturating_add(256);
    let availability = control_plane
        .availability(agent_id)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "agent.budgetAvailabilityReadFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if estimated_input >= availability.remaining_tokens {
        return Err(CliError::Config {
            reason: t("cli.agentRuntime.tokenBudgetExhausted"),
        });
    }
    let api = &context.runtime_config.project.api;
    let (input_price, output_price) =
        match (api.input_price_per_million, api.output_price_per_million) {
            (Some(input), Some(output)) => (input, output),
            (None, None) => {
                tracing::warn!(
                    agent_id = %agent_id.as_str(),
                    "{}",
                    t("agent.budgetUnpricedPolicy")
                );
                (0.0, 0.0)
            }
            _ => {
                return Err(CliError::Config {
                    reason: t("agent.budgetPricingIncomplete").to_string(),
                });
            }
        };
    let estimated_input_cost = estimated_input as f64 * input_price / 1_000_000.0;
    if estimated_input_cost > availability.remaining_cost_usd {
        return Err(CliError::Config {
            reason: t("cli.agentRuntime.costBudgetExhausted"),
        });
    }
    let token_limited_output = availability
        .remaining_tokens
        .saturating_sub(estimated_input);
    let configured_output = api
        .max_tokens
        .unwrap_or(8192)
        .clamp(1, poem_api::MAX_PROVIDER_MAX_TOKENS as u32) as u64;
    let cost_limited_output = if output_price > 0.0 {
        ((availability.remaining_cost_usd - estimated_input_cost).max(0.0) * 1_000_000.0
            / output_price)
            .floor() as u64
    } else {
        configured_output
    };
    let max_output_tokens = configured_output
        .min(token_limited_output)
        .min(cost_limited_output);
    if max_output_tokens == 0 {
        return Err(CliError::Config {
            reason: t("cli.agentRuntime.outputOrCostBudgetExhausted"),
        });
    }
    let reserved_tokens = estimated_input.saturating_add(max_output_tokens);
    let reserved_cost = (estimated_input as f64 * input_price
        + max_output_tokens as f64 * output_price)
        / 1_000_000.0;
    let reservation = AgentBudgetReservationLease {
        id: format!(
            "agent-request:{}:{}",
            agent_id.as_str(),
            uuid::Uuid::new_v4()
        ),
    };
    control_plane
        .reserve(
            format!("agent-budget-reserve:{}", reservation.id),
            reservation.id.clone(),
            agent_id,
            reserved_tokens,
            reserved_cost,
        )
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "agent.budgetReservationFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    Ok((
        query_control.with_max_output_tokens_override(max_output_tokens as usize),
        reservation,
    ))
}

fn release_agent_query_budget(
    control_plane: &DurableAgentControlPlane,
    agent_id: &AgentId,
    reservation: &AgentBudgetReservationLease,
) {
    let _ = control_plane.release_reservation(
        format!("agent-budget-release:{}", reservation.id),
        reservation.id.clone(),
        agent_id,
    );
}

impl Drop for AgentDeadlineGuard {
    fn drop(&mut self) {
        if let Some(completed) = self.completed.take() {
            let _ = completed.send(());
        }
    }
}

#[path = "agent_worker_settlement.rs"]
mod worker_settlement;

#[path = "agent_round_mailbox.rs"]
mod round_mailbox;
pub use round_mailbox::AgentRoundMailbox;

#[cfg(test)]
#[path = "agent_worker_lifecycle_tests.rs"]
mod worker_lifecycle_tests;

thread_local! {
    /// 当前线程正在执行的 `Agent` 工具控制句柄。
    ///
    /// `launch_agent_with_execution_context_and_control` 在同一线程同步调用
    /// `launch_agent_with_execution_context`，因此用线程局部把控制句柄传进去，
    /// 避免改动已有多处调用的方法签名。
    static CURRENT_AGENT_TOOL_CONTROL: std::cell::RefCell<Option<poem_tools::ToolExecutionControl>> =
        const { std::cell::RefCell::new(None) };
}

/// 前台子代理的取消登记守卫：任务结束（成功/失败/取消）时移除登记并停止桥接线程。
struct ForegroundAgentCancellationGuard {
    active: Arc<Mutex<BTreeMap<AgentId, CancellationToken>>>,
    agent_id: AgentId,
    done: Arc<AtomicBool>,
}

impl Drop for ForegroundAgentCancellationGuard {
    fn drop(&mut self) {
        self.done.store(true, Ordering::SeqCst);
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.agent_id);
        }
    }
}

/// 把工具层的取消信号桥接到子代理的查询取消令牌。
///
/// `ToolExecutionControl` 没有回调订阅，因此用 50ms 轮询；`done` 由守卫在
/// 查询结束时置位，避免线程泄漏。
fn spawn_tool_control_bridge(
    control: poem_tools::ToolExecutionControl,
    cancellation: CancellationToken,
    done: Arc<AtomicBool>,
) {
    let _ = thread::Builder::new()
        .name("agent-tool-cancel-bridge".to_string())
        .spawn(move || {
            while !done.load(Ordering::SeqCst) {
                if control.is_cancelled() || control.is_timed_out() {
                    cancellation.cancel();
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
}

/// 仅测试使用的便捷包装：创建一个未登记的取消令牌。
#[cfg(test)]
fn arm_agent_wall_time_deadline(
    control_plane: Arc<DurableAgentControlPlane>,
    agent_id: AgentId,
) -> (QueryControl, AgentDeadlineGuard) {
    arm_agent_wall_time_deadline_with_token(control_plane, agent_id, CancellationToken::new())
}

fn arm_agent_wall_time_deadline_with_token(
    control_plane: Arc<DurableAgentControlPlane>,
    agent_id: AgentId,
    token: CancellationToken,
) -> (QueryControl, AgentDeadlineGuard) {
    let control = QueryControl::with_cancellation_token(token);
    let cancellation = control.cancellation_token.clone();
    let max_wall_time = control_plane.budget().max_wall_time;
    let timeout = control_plane
        .supervisor()
        .snapshot()
        .ok()
        .and_then(|snapshot| {
            snapshot
                .runs
                .into_iter()
                .find(|run| run.spec.id == agent_id)
                .map(|run| {
                    let elapsed = run
                        .started_at_ms
                        .map(|started| {
                            Duration::from_millis(
                                (SystemTime::now()
                                    .duration_since(UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_millis() as u64)
                                    .saturating_sub(started),
                            )
                        })
                        .unwrap_or_default();
                    max_wall_time.saturating_sub(elapsed)
                })
        })
        .unwrap_or(Duration::ZERO);
    let (completed, done) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let started = std::time::Instant::now();
        loop {
            let remaining = timeout.saturating_sub(started.elapsed());
            let wait = remaining.min(Duration::from_millis(250));
            match done.recv_timeout(wait) {
                Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }

            // The durable journal is shared across processes, while CancellationToken is
            // process-local. Poll the authoritative state so a TaskStop issued by another
            // Poem process still interrupts this worker's live query.
            if control_plane.snapshot(&agent_id).is_ok_and(|snapshot| {
                matches!(
                    snapshot.state,
                    poem_agent::ControlAgentState::Cancelled
                        | poem_agent::ControlAgentState::Suspended
                )
            }) {
                cancellation.cancel();
                return;
            }

            if started.elapsed() >= timeout {
                cancellation.cancel();
                let _ = control_plane.cancel_running_worker(
                    format!("agent-wall-timeout:{}", agent_id.as_str()),
                    &agent_id,
                );
                return;
            }
        }
    });
    (
        control,
        AgentDeadlineGuard {
            completed: Some(completed),
        },
    )
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentTranscriptSnapshot {
    pub agent_id: String,
    pub session_id: String,
    pub messages: Vec<Message>,
    pub events: Vec<serde_json::Value>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub provider_name: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
}

/// Explicit, idempotent ownership migration. Never overwrites another owner's claim.
pub fn claim_legacy_subagent_history(context: &CliContext, agent_id: &str) -> Result<(), CliError> {
    let _session_io = crate::session_agent_state::session_io_guard();
    let fail = |reason: String| CliError::Config { reason };
    if agent_id.is_empty()
        || agent_id.len() > 120
        || !agent_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(fail(t("cli.agentRuntime.invalidLegacyAgentId")));
    }
    let parent = context
        .config
        .get("agentTranscriptParentSessionId")
        .or_else(|| context.config.get("currentSessionId"))
        .ok_or_else(|| fail(t("cli.agentRuntime.parentSessionRequired")))?;
    if poem_session::root_registry::is_deleted(parent) {
        return Err(fail(t("cli.agentRuntime.parentSessionDeleted")));
    }
    let legacy = SessionId::new(format!("subagent-{agent_id}")).map_err(|e| fail(e.to_string()))?;
    let path = subagent_session_store(context).transcript_path(&legacy);
    if let Some(owner) =
        crate::subagent_transcript::read_owner_for_task_snapshot(&path).map_err(fail)?
    {
        return if &owner == parent {
            Ok(())
        } else {
            Err(fail(t("cli.agentRuntime.legacyHistoryOtherParent")))
        };
    }
    let events = crate::subagent_transcript::load_events_in_sessions(
        &subagent_storage_root(context),
        legacy.as_str(),
    )
    .map_err(fail)?;
    if !path.is_file() && events.is_empty() {
        return Err(fail(t("cli.agentRuntime.legacyHistoryNotFound")));
    }
    let owner_path = path.with_file_name("agent-owner.json");
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(owner_path)
        .map_err(|e| {
            fail(t_with_params(
                "cli.agentRuntime.legacyOwnershipClaimFailed",
                &[("error", &e.to_string())],
            ))
        })?;
    let bytes = serde_json::to_vec(&serde_json::json!({"parentSessionId":parent}))
        .map_err(|e| fail(e.to_string()))?;
    file.write_all(&bytes)
        .and_then(|_| file.sync_all())
        .map_err(|e| fail(e.to_string()))
}

pub fn load_subagent_transcript_snapshot(
    context: &CliContext,
    agent_id: &str,
) -> Result<SubagentTranscriptSnapshot, CliError> {
    if !agent_context_is_current(context) {
        return Err(CliError::Config {
            reason: t("cli.agentRuntime.parentSessionDeleted"),
        });
    }
    let agent_id = AgentId::new(agent_id.to_string()).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.agentRuntime.invalidAgentId",
            &[("error", &error.to_string())],
        ),
    })?;
    let mut session_id = subagent_session_id(context, &agent_id)?;
    let transcript_path = subagent_session_store(context).transcript_path(&session_id);
    let scoped_history_exists =
        subagent_history_exists(&subagent_session_store(context), &session_id)?;
    let mut warnings = Vec::new();
    let mut read_events =
        |id: &SessionId, history_exists: bool| -> Result<Vec<serde_json::Value>, CliError> {
            match crate::subagent_transcript::load_events_in_sessions(
                &subagent_storage_root(context),
                id.as_str(),
            ) {
                Ok(events) => Ok(events),
                Err(reason) if history_exists => {
                    warnings.push(t_with_params(
                        "cli.agentRuntime.executionEventsLoadFailed",
                        &[("reason", &reason.to_string())],
                    ));
                    Ok(Vec::new())
                }
                Err(reason) => Err(CliError::Config { reason }),
            }
        };
    let mut events = read_events(&session_id, scoped_history_exists)?;
    // Read-only compatibility for records created before parent-session scoping.
    // New workers never resume this ambiguous legacy path automatically.
    if !scoped_history_exists
        && events.is_empty()
        && agent_id.as_str().len() <= 120
        && agent_id.as_str().chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        })
    {
        let legacy =
            SessionId::new(format!("subagent-{}", agent_id.as_str())).map_err(|error| {
                CliError::Config {
                    reason: error.to_string(),
                }
            })?;
        let root = subagent_storage_root(context);
        let legacy_path = subagent_session_store(context).transcript_path(&legacy);
        let owner = crate::subagent_transcript::read_owner_for_task_snapshot(&legacy_path)
            .map_err(|reason| CliError::Config { reason })?;
        let parent = context
            .config
            .get("agentTranscriptParentSessionId")
            .or_else(|| context.config.get("currentSessionId"));
        // An explicit owner is authoritative; never borrow another parent's history.
        let compatible = owner.as_ref().is_none_or(|owner| parent == Some(owner));
        let unowned_is_ambiguous = owner.is_none()
            && parent.is_some_and(|parent| {
                std::fs::read_dir(&root).ok().is_some_and(|entries| {
                    entries.flatten().any(|entry| {
                        let name = entry.file_name().to_string_lossy().to_string();
                        !name.starts_with("subagent-")
                            && name != *parent
                            && entry.path().join("transcript.poemai.txt").is_file()
                    })
                })
            });
        if compatible && unowned_is_ambiguous {
            return Err(CliError::Config {
                reason: t("cli.agentRuntime.legacyHistoryNoOwner"),
            });
        }

        if compatible {
            let legacy_events = read_events(&legacy, legacy_path.is_file())?;
            if legacy_path.is_file() || !legacy_events.is_empty() {
                session_id = legacy;
                events = legacy_events;
            }
        }
    }
    if !subagent_history_exists(&subagent_session_store(context), &session_id)? && events.is_empty()
    {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.agentRuntime.transcriptNotFound",
                &[
                    ("agent", agent_id.as_str()),
                    ("path", &transcript_path.display().to_string()),
                ],
            ),
        });
    }
    let messages = load_subagent_history(context, &session_id)?.unwrap_or_default();
    let (request, selection) = if let Some(parent) =
        context.config.get("sessionAgentTasksSessionId")
    {
        let parent = SessionId::new(parent.clone()).map_err(|e| CliError::Config {
            reason: e.to_string(),
        })?;
        let handles = crate::runtime::runtime_agent_session_handles(context, &parent)?;
        let mut manager = handles.task_manager.lock().map_err(|e| CliError::Config {
            reason: e.to_string(),
        })?;
        manager
            .refresh_snapshot(&handles.task_snapshot_path())
            .map_err(|e| CliError::Config {
                reason: e.to_string(),
            })?;
        let task_id = TaskId::new(agent_id.as_str()).map_err(|e| CliError::Config {
            reason: e.to_string(),
        })?;
        manager
            .get(&task_id)
            .map(|task| {
                (
                    task.metadata
                        .get("agentLaunchRequest")
                        .cloned()
                        .and_then(|value| serde_json::from_value::<AgentLaunchRequest>(value).ok()),
                    agent_api_selection_from_metadata(&task.metadata),
                )
            })
            .unwrap_or_default()
    } else {
        (None, AgentApiSelection::default())
    };
    let mut effective = context.clone();
    if let Err(reason) =
        apply_agent_api_selection(context, &mut effective, request.as_ref(), &selection)
    {
        warnings.push(reason);
    }
    let profile_id = selection
        .profile_id
        .as_deref()
        .or_else(|| {
            request
                .as_ref()
                .and_then(|request| request.api_profile.as_deref())
        })
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    Ok(SubagentTranscriptSnapshot {
        agent_id: agent_id.as_str().to_string(),
        session_id: session_id.as_str().to_string(),
        messages,
        events,
        warnings,
        model: effective.runtime_config.project.api.model.clone(),
        profile_id,
        provider: effective.runtime_config.project.api.provider.clone(),
        provider_name: effective.config.get("agentApiProviderName").cloned(),
        base_url: effective.runtime_config.project.api.base_url.clone(),
    })
}

fn agent_spec_from_launch_request(request: &AgentLaunchRequest, agent_id: AgentId) -> AgentSpec {
    AgentSpec {
        id: agent_id,
        role: request.agent_type.clone(),
        prompt: request.prompt.clone(),
        background: true,
        capabilities: Vec::new(),
        subscriptions: Vec::new(),
        max_runtime_secs: None,
        max_message_rounds: None,
    }
}

/// CLI 接线的 Agent 运行时：支持前台 `completed` 与后台真实 worker。
#[derive(Clone)]
pub struct CliAgentRuntime {
    context: Arc<CliContext>,
    task_manager: Arc<Mutex<TaskManager>>,
    supervisor: Arc<DurableAgentSupervisor>,
    control_plane: Arc<DurableAgentControlPlane>,
    output_store: Option<Arc<TaskOutputDiskStore>>,
    task_snapshot_path: PathBuf,
    executor: Arc<SubagentQueryExecutor>,
    recovery_started: Arc<AtomicBool>,
    active_cancellations: Arc<Mutex<BTreeMap<AgentId, CancellationToken>>>,
}

struct ActiveAgentCancellationGuard {
    active: Arc<Mutex<BTreeMap<AgentId, CancellationToken>>>,
    agent_id: AgentId,
}

impl Drop for ActiveAgentCancellationGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.active.lock() {
            active.remove(&self.agent_id);
        }
    }
}

impl CliAgentRuntime {
    /// Resolve an Agent launch name against both durable stores.
    ///
    /// The model may explicitly reuse a friendly `name` (for example
    /// `quality_agent`）进行多次并行启动。Agent 和 Task ID 是持久的，不能被覆盖，
    /// 因此静默复用该名称会使第二次启动在工作线程开始前失败。保留
    /// requested name for the first launch and add a UUID suffix only when a
    /// 已存在的持久化冲突。解析后的名称会写入启动请求并作为 `agentId` 返回，
    /// 从而让恢复流程和 `TaskOutput` 使用同一身份。
    fn request_with_unique_name(
        &self,
        request: &AgentLaunchRequest,
    ) -> Result<AgentLaunchRequest, ToolError> {
        let mut candidate = request.name.clone();
        for _ in 0..8 {
            let task_id =
                TaskId::new(candidate.clone()).map_err(|error| ToolError::InvalidInput {
                    reason: t_with_params("agent.invalidTaskId", &[("error", &error.to_string())]),
                })?;
            let task_exists = self
                .task_manager
                .lock()
                .map_err(|_| ToolError::InvalidInput {
                    reason: t("cli.agentTaskManagerLockFailed").to_string(),
                })?
                .get(&task_id)
                .is_some();
            let agent_exists = self
                .supervisor
                .snapshot()
                .map_err(|error| ToolError::InvalidInput {
                    reason: t_with_params(
                        "agent.supervisorStateReadFailed",
                        &[("error", &error.to_string())],
                    ),
                })?
                .runs
                .iter()
                .any(|run| run.spec.id.as_str() == candidate);
            if !task_exists && !agent_exists {
                let mut resolved = request.clone();
                resolved.name = candidate;
                return Ok(resolved);
            }
            candidate = format!("{}-{}", request.name, uuid::Uuid::new_v4());
        }
        Err(ToolError::InvalidInput {
            reason: t_with_params("agent.duplicateId", &[("id", &request.name)]),
        })
    }

    pub fn new(
        context: Arc<CliContext>,
        task_manager: Arc<Mutex<TaskManager>>,
        supervisor: Arc<DurableAgentSupervisor>,
        output_store: Option<Arc<TaskOutputDiskStore>>,
        task_snapshot_path: PathBuf,
        executor: Arc<SubagentQueryExecutor>,
        recovery_started: Arc<AtomicBool>,
    ) -> Self {
        let control_plane = Arc::new(DurableAgentControlPlane::with_defaults(supervisor));
        Self::new_with_control_plane(
            context,
            task_manager,
            control_plane,
            output_store,
            task_snapshot_path,
            executor,
            recovery_started,
        )
    }

    pub fn new_with_control_plane(
        context: Arc<CliContext>,
        task_manager: Arc<Mutex<TaskManager>>,
        control_plane: Arc<DurableAgentControlPlane>,
        output_store: Option<Arc<TaskOutputDiskStore>>,
        task_snapshot_path: PathBuf,
        executor: Arc<SubagentQueryExecutor>,
        recovery_started: Arc<AtomicBool>,
    ) -> Self {
        Self::new_with_control_plane_and_cancellations(
            context,
            task_manager,
            control_plane,
            output_store,
            task_snapshot_path,
            executor,
            recovery_started,
            Arc::new(Mutex::new(BTreeMap::new())),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_control_plane_and_cancellations(
        context: Arc<CliContext>,
        task_manager: Arc<Mutex<TaskManager>>,
        control_plane: Arc<DurableAgentControlPlane>,
        output_store: Option<Arc<TaskOutputDiskStore>>,
        task_snapshot_path: PathBuf,
        executor: Arc<SubagentQueryExecutor>,
        recovery_started: Arc<AtomicBool>,
        active_cancellations: Arc<Mutex<BTreeMap<AgentId, CancellationToken>>>,
    ) -> Self {
        let supervisor = control_plane.supervisor();
        Self {
            context,
            task_manager,
            control_plane,
            supervisor,
            output_store,
            task_snapshot_path,
            executor,
            recovery_started,
            active_cancellations,
        }
    }

    fn recover_background_workers(&self) {
        self.recover_background_workers_for(None);
    }
    fn recover_background_workers_for(&self, only: Option<&AgentId>) {
        let _io = crate::session_agent_state::session_io_guard();
        if (only.is_none() && self.recovery_started.load(Ordering::Acquire))
            || !agent_context_is_current(&self.context)
        {
            return;
        }
        let tasks = match self.task_manager.lock() {
            Ok(manager) => manager.list_background_running(),
            Err(error) => {
                tracing::error!(%error, "{}", t("cli.log.agentRecoveryFailed"));
                return;
            }
        };
        if only.is_none() {
            // Publish before starting workers: an immediate asynchronous lock/open
            // failure may clear this flag and must not be overwritten at the end.
            self.recovery_started.store(true, Ordering::Release);
        }
        let mut failed = false;
        let mut recoverable_agent_ids = std::collections::BTreeSet::new();
        for task in tasks {
            if only.is_some_and(|agent| agent.as_str() != task.id.as_str()) {
                continue;
            }
            let task_id = task.id.clone();
            let request = task
                .metadata
                .get("agentLaunchRequest")
                .cloned()
                .ok_or_else(|| t("agent.missingLaunchRequest").to_string())
                .and_then(|value| {
                    serde_json::from_value::<AgentLaunchRequest>(value).map_err(|error| {
                        t_with_params(
                            "agent.launchRequestCorrupted",
                            &[("error", &error.to_string())],
                        )
                    })
                });
            let context_id = task
                .metadata
                .get("parentContextId")
                .and_then(serde_json::Value::as_str)
                .map(ToString::to_string);
            match request {
                Ok(mut request) => {
                    let Ok(agent_id) = AgentId::new(request.name.clone()) else {
                        failed |= self
                            .fail_recovered_task(&task_id, &t("agent.invalidRecoveredId"))
                            .is_err();
                        continue;
                    };
                    recoverable_agent_ids.insert(agent_id.clone());
                    if self
                        .active_cancellations
                        .lock()
                        .is_ok_and(|active| active.contains_key(&agent_id))
                    {
                        continue;
                    }
                    match self.reconcile_running_task_with_supervisor(&task_id, &agent_id, &request)
                    {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(reason) => {
                            failed |= self.fail_recovered_task(&task_id, &reason).is_err();
                            continue;
                        }
                    }
                    // A pause may happen before the first query creates a transcript.
                    // Keep its original instruction until there is history to continue.
                    // Corrupt/unreadable history still fails in the worker's normal loader.
                    let has_history = subagent_session_id(&self.context, &agent_id)
                        .and_then(|session| load_subagent_history(&self.context, &session))
                        .is_ok_and(|history| history.is_some());
                    if has_history {
                        request.prompt =
                            poem_session::CONTINUE_FROM_INTERRUPTION_PROMPT.to_string();
                    }
                    request.run_in_background = true;
                    self.spawn_background_worker(
                        request, agent_id, task_id, None, context_id, true,
                    );
                }
                Err(error) => {
                    failed |= self.fail_recovered_task(&task_id, &error).is_err();
                }
            }
        }
        if only.is_none() {
            failed |= !self.fail_orphaned_running_agents(&recoverable_agent_ids);
            if failed {
                self.recovery_started.store(false, Ordering::Release);
            }
        }
    }

    fn reconcile_running_task_with_supervisor(
        &self,
        task_id: &TaskId,
        agent_id: &AgentId,
        request: &AgentLaunchRequest,
    ) -> Result<bool, String> {
        let snapshot = self.supervisor.snapshot().map_err(|error| {
            t_with_params(
                "agent.supervisorStateReadFailed",
                &[("error", &error.to_string())],
            )
        })?;
        let run = snapshot
            .runs
            .into_iter()
            .find(|run| run.spec.id == *agent_id);
        match run {
            Some(run) => match run.status {
                poem_agent::AgentStatus::Finished => {
                    self.finish_recovered_task(
                        task_id,
                        Some(worker_settlement::completed_output_text(run.output)),
                    )?;
                    Ok(true)
                }
                poem_agent::AgentStatus::Failed => {
                    self.fail_recovered_task(
                        task_id,
                        run.error
                            .as_deref()
                            .unwrap_or(&t("agent.supervisorRecordedFailed")),
                    )?;
                    Ok(true)
                }
                poem_agent::AgentStatus::Cancelled => {
                    self.stop_recovered_task(task_id)?;
                    Ok(true)
                }
                poem_agent::AgentStatus::Idle => {
                    self.control_plane
                        .start(
                            format!("agent-recovery-run:{}", agent_id.as_str()),
                            agent_id,
                        )
                        .map_err(|error| {
                            t_with_params(
                                "agent.idleStateRestoreFailed",
                                &[("error", &error.to_string())],
                            )
                        })?;
                    Ok(false)
                }
                poem_agent::AgentStatus::Running => Ok(false),
                poem_agent::AgentStatus::WaitingForMessage => Ok(true),
            },
            None => {
                let spec = agent_spec_from_launch_request(request, agent_id.clone());
                self.control_plane
                    .launch(
                        format!("agent-recovery-create:{}", agent_id.as_str()),
                        None,
                        spec,
                    )
                    .map_err(|error| {
                        t_with_params(
                            "agent.rebuildSupervisorFailed",
                            &[("error", &error.to_string())],
                        )
                    })?;
                Ok(false)
            }
        }
    }

    fn finish_recovered_task(
        &self,
        task_id: &TaskId,
        result: Option<String>,
    ) -> Result<(), String> {
        let mut manager = self
            .task_manager
            .lock()
            .map_err(|_| t("agent.taskManagerLockFailed"))?;
        let previous = manager.clone();
        manager
            .mark_agent_completed_with_result_for_lifecycle(task_id, result)
            .map_err(|error| {
                t_with_params(
                    "agent.syncCompletedFailed",
                    &[("error", &error.to_string())],
                )
            })?;
        if let Err(error) = manager.save_snapshot(&self.task_snapshot_path) {
            manager.restore_memory(previous);
            return Err(t_with_params(
                "agent.saveCompletedFailed",
                &[("error", &error.to_string())],
            ));
        }
        Ok(())
    }

    fn stop_recovered_task(&self, task_id: &TaskId) -> Result<(), String> {
        let mut manager = self
            .task_manager
            .lock()
            .map_err(|_| t("agent.taskManagerLockFailed"))?;
        let previous = manager.clone();
        manager
            .mark_agent_stopped_for_lifecycle(task_id)
            .map_err(|error| {
                t_with_params("agent.syncStoppedFailed", &[("error", &error.to_string())])
            })?;
        if let Err(error) = manager.save_snapshot(&self.task_snapshot_path) {
            manager.restore_memory(previous);
            return Err(t_with_params(
                "agent.saveStoppedFailed",
                &[("error", &error.to_string())],
            ));
        }
        Ok(())
    }

    fn fail_orphaned_running_agents(
        &self,
        recoverable_agent_ids: &std::collections::BTreeSet<AgentId>,
    ) -> bool {
        let mut succeeded = true;
        let Ok(snapshot) = self.supervisor.snapshot() else {
            return false;
        };
        for run in snapshot.runs {
            if !run.is_running() || recoverable_agent_ids.contains(&run.spec.id) {
                continue;
            }
            let agent_id = run.spec.id.clone();
            let reason = t("agent.supervisorRunningNoTask").to_string();
            succeeded &= self
                .control_plane
                .fail(
                    format!("agent-recovery-orphaned:{}", agent_id.as_str()),
                    &agent_id,
                    reason,
                )
                .is_ok();
        }
        succeeded
    }

    fn fail_recovered_task(&self, task_id: &TaskId, reason: &str) -> Result<(), String> {
        let mut manager = self.task_manager.lock().map_err(|e| e.to_string())?;
        let previous = manager.clone();
        manager
            .mark_agent_failed_for_lifecycle(task_id, reason.to_string())
            .map_err(|e| e.to_string())?;
        if let Err(error) = manager.save_snapshot(&self.task_snapshot_path) {
            manager.restore_memory(previous);
            return Err(error.to_string());
        }
        Ok(())
    }

    fn parent_agent_id(&self) -> Option<AgentId> {
        self.context
            .agent_worker_name
            .as_deref()
            .and_then(|value| AgentId::new(value.to_string()).ok())
    }

    fn register_background_lifecycle(
        &self,
        request: &AgentLaunchRequest,
        context_id: Option<&str>,
    ) -> Result<(AgentId, TaskId, Option<String>), ToolError> {
        let agent_id =
            AgentId::new(request.name.clone()).map_err(|error| ToolError::InvalidInput {
                reason: t_with_params("agent.invalidId", &[("error", &error.to_string())]),
            })?;
        let task_id =
            TaskId::new(request.name.clone()).map_err(|error| ToolError::InvalidInput {
                reason: t_with_params("agent.invalidTaskId", &[("error", &error.to_string())]),
            })?;
        let output_file = if let Some(store) = &self.output_store {
            Some(
                store
                    .init_task_output(&task_id)
                    .map_err(|error| ToolError::InvalidInput {
                        reason: t_with_params(
                            "cli.initAgentOutputFileFailed",
                            &[("error", &error.to_string())],
                        ),
                    })?
                    .display()
                    .to_string(),
            )
        } else {
            None
        };
        let previous_manager = {
            let mut manager = self
                .task_manager
                .lock()
                .map_err(|_| ToolError::InvalidInput {
                    reason: t("cli.agentTaskManagerLockFailed").to_string(),
                })?;
            let previous = manager.clone();
            manager
                .create_local_agent_for_lifecycle(
                    task_id.clone(),
                    request.description.clone(),
                    request.prompt.clone(),
                    true,
                    true,
                )
                .map_err(|error| ToolError::InvalidInput {
                    reason: t_with_params(
                        "cli.registerAgentLifecycleTaskFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
            let request_value =
                serde_json::to_value(request).map_err(|error| ToolError::InvalidInput {
                    reason: t_with_params(
                        "cli.serializeAgentLaunchRequestFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
            manager
                .set_metadata(&task_id, "agentLaunchRequest", request_value)
                .map_err(|error| ToolError::InvalidInput {
                    reason: t_with_params(
                        "cli.saveAgentLaunchRequestFailed",
                        &[("error", &error.to_string())],
                    ),
                })?;
            if let Some(context_id) = context_id {
                manager
                    .set_metadata(&task_id, "parentContextId", context_id)
                    .map_err(|error| ToolError::InvalidInput {
                        reason: t_with_params(
                            "cli.saveAgentLaunchRequestFailed",
                            &[("error", &error.to_string())],
                        ),
                    })?;
            }
            if let Err(error) = manager.save_snapshot(&self.task_snapshot_path) {
                manager.restore_memory(previous);
                if let Some(path) = output_file.as_deref() {
                    let _ = std::fs::remove_file(path);
                }
                return Err(ToolError::InvalidInput {
                    reason: t_with_params(
                        "cli.persistAgentLifecycleTaskFailed",
                        &[("error", &error.to_string())],
                    ),
                });
            }
            previous
        };

        let supervisor_result = {
            let spec = agent_spec_from_launch_request(request, agent_id.clone());
            let parent = self.parent_agent_id();
            self.control_plane.launch(
                format!("agent-launch:{}", agent_id.as_str()),
                parent.as_ref(),
                spec,
            )
        };
        if let Err(error) = supervisor_result {
            let mut manager = self
                .task_manager
                .lock()
                .map_err(|_| ToolError::InvalidInput {
                    reason: t("agent.taskManagerRollbackLockFailed").to_string(),
                })?;
            manager.restore_memory(previous_manager);
            manager
                .save_snapshot(&self.task_snapshot_path)
                .map_err(|rollback_error| ToolError::InvalidInput {
                    reason: t_with_params(
                        "agent.launchPersistRollbackFailed",
                        &[
                            ("error", &error.to_string()),
                            ("rollback_error", &rollback_error.to_string()),
                        ],
                    ),
                })?;
            if let Some(path) = output_file.as_deref() {
                let _ = std::fs::remove_file(path);
            }
            return Err(ToolError::InvalidInput {
                reason: t_with_params(
                    "cli.persistAgentLaunchFailed",
                    &[("error", &error.to_string())],
                ),
            });
        }

        Ok((agent_id, task_id, output_file))
    }

    fn spawn_background_worker(
        &self,
        request: AgentLaunchRequest,
        agent_id: AgentId,
        task_id: TaskId,
        trace_context: Option<TraceContext>,
        context_id: Option<String>,
        recovering: bool,
    ) {
        let context = self.context.clone();
        let task_manager = self.task_manager.clone();
        let control_plane = self.control_plane.clone();
        let output_store = self.output_store.clone();
        let task_snapshot_path = self.task_snapshot_path.clone();
        let executor = self.executor.clone();
        let active_cancellations = self.active_cancellations.clone();
        let recovery_started = self.recovery_started.clone();
        let cancellation = CancellationToken::new();
        if let Ok(mut active) = self.active_cancellations.lock() {
            active.insert(agent_id.clone(), cancellation.clone());
        }

        let failed_task = task_id.clone();
        let failed_agent = agent_id.clone();
        let spawned=thread::Builder::new().name(format!("agent-{}",agent_id.as_str())).stack_size(32*1024*1024).spawn(move || {
            let mut active_guard = Some(ActiveAgentCancellationGuard {
                active: active_cancellations,
                agent_id: agent_id.clone(),
            });
            let worker_supervisor = control_plane.supervisor();
            let worker_agent_id = agent_id.clone();
            let worker_result = worker_supervisor.with_agent_worker_lock(&worker_agent_id, || {
            match control_plane.snapshot(&agent_id) {
                Ok(snapshot) if snapshot.state == poem_agent::ControlAgentState::Running => {}
                Ok(_) => return,
                Err(error) => {
                    recovery_started.store(false, Ordering::Release);
                    tracing::error!(agent_id = %agent_id.as_str(), %error, "Agent worker could not verify durable state after acquiring its lifecycle lock");
                    return;
                }
            }
            let worker_epoch = uuid::Uuid::new_v4();
            if recovering {
                // Only the owner of this lifecycle may reclaim reservations left by
                // a crashed predecessor. A competing recovery must not erase the
                // live worker's budget reservations while waiting for its lock.
                if let Err(error) = control_plane.release_all_reservations(
                    format!("agent-recovery-release-reservations:{}:{worker_epoch}", agent_id.as_str()),
                    &agent_id,
                ) {
                    recovery_started.store(false, Ordering::Release);
                    tracing::error!(agent_id = %agent_id.as_str(), %error, "Agent recovery could not release abandoned reservations");
                    return;
                }
            }
            let (mut query_control, _deadline_guard) = arm_agent_wall_time_deadline_with_token(
                control_plane.clone(),
                agent_id.clone(),
                cancellation.clone(),
            );
            if let Some(context_id) = context_id {
                query_control = query_control.with_context_id(context_id);
            }
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_background_agent_lifecycle(
                    &context,
                    &executor,
                    &control_plane,
                    &request,
                    &agent_id,
                    trace_context,
                    query_control,
                    recovering,
                )
            }))
            .unwrap_or_else(|panic| {
                Err(CliError::Config {
                    reason: t_with_params(
                        "cli.agentRuntime.workerPanicked",
                        &[("detail", &panic_payload_text(panic))],
                    ),
                })
            });
            let _session_io = crate::session_agent_state::session_io_guard();
            // Remove this worker's live registration before releasing session I/O.
            // A follow-up may reopen Completed immediately; it must then schedule a
            // new worker instead of mistaking this finalizing worker for a consumer.
            let _active_guard = active_guard.take();
            if !agent_context_is_current(&context) { return; }
            if let Err(error) = worker_settlement::settle_background_worker(
                &control_plane,
                &task_manager,
                &task_snapshot_path,
                output_store.as_deref(),
                &agent_id,
                &task_id,
                &worker_epoch.to_string(),
                cancellation.is_cancelled(),
                result,
            ) {
                // The supervisor decision remains authoritative. Recovery repairs
                // an incomplete Task projection without executing the model again.
                recovery_started.store(false, Ordering::Release);
                tracing::error!(agent_id = %agent_id.as_str(), %error, "Agent worker settlement or Task projection failed");
            }
            });
            if let Err(error) = worker_result {
                recovery_started.store(false, Ordering::Release);
                tracing::error!(agent_id = %agent_id.as_str(), %error, "Agent worker could not acquire its durable lifecycle lock");
            }
        });
        if let Err(error) = spawned {
            self.recovery_started.store(false, Ordering::Release);
            if let Ok(mut active) = self.active_cancellations.lock() {
                active.remove(&failed_agent);
            }
            let reason = t_with_params(
                "cli.agentRuntime.threadCreationFailed",
                &[("error", &error.to_string())],
            );
            if let Err(error) = self.fail_recovered_task(&failed_task, &reason) {
                tracing::error!(%error, "{}", t("cli.log.persistSpawnFailureFailed"));
            }
            let _ = self.control_plane.fail(
                format!("agent-spawn-failed:{}", failed_agent.as_str()),
                &failed_agent,
                reason,
            );
        }
    }

    fn require_current(&self) -> Result<(), ToolError> {
        if !agent_context_is_current(&self.context) {
            return Err(ToolError::InvalidInput {
                reason: t("cli.agentRuntime.staleOrDeletedParentSession"),
            });
        }
        Ok(())
    }
    fn stop_agent_runtime(&self, agent_id: &str) -> Result<(), ToolError> {
        let _io = crate::session_agent_state::session_io_guard();
        self.require_current()?;
        let id = AgentId::new(agent_id.to_string()).map_err(|error| ToolError::InvalidInput {
            reason: t_with_params("agent.invalidId", &[("error", &error.to_string())]),
        })?;
        let token = self
            .active_cancellations
            .lock()
            .map_err(|_| ToolError::Unsupported {
                tool_name: "TaskStop".to_string(),
                reason: t("cli.agentRuntime.cancellationRegistryUnavailable"),
            })?
            .get(&id)
            .cloned()
            .ok_or_else(|| ToolError::Unsupported {
                tool_name: "TaskStop".to_string(),
                reason: t_with_params(
                    "cli.agentRuntime.noLiveWorker",
                    &[("agent_id", &agent_id.to_string())],
                ),
            })?;
        cancel_agent_subtree_workers(
            &self.control_plane,
            &self.active_cancellations,
            &id,
            &token,
            format!("agent-stop:{agent_id}"),
        )
    }
}

/// Commit a durable subtree stop and cancel every live worker token in that subtree.
/// Enumerating after the commit makes a retry safe when the durable event was committed
/// but the process exited before it could signal in-memory cancellation tokens.
fn cancel_agent_subtree_workers(
    control_plane: &DurableAgentControlPlane,
    active_cancellations: &Arc<Mutex<BTreeMap<AgentId, CancellationToken>>>,
    root: &AgentId,
    root_token: &CancellationToken,
    event_id: String,
) -> Result<(), ToolError> {
    control_plane
        .cancel_subtree(event_id, root)
        .map_err(|error| ToolError::Unsupported {
            tool_name: "TaskStop".to_string(),
            reason: t_with_params(
                "cli.agentRuntime.cancellationFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    let descendants = control_plane
        .list_descendants(Some(root))
        .map_err(|error| ToolError::Unsupported {
            tool_name: "TaskStop".to_string(),
            reason: t_with_params(
                "cli.agentRuntime.cancellationFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    root_token.cancel();
    let registry = active_cancellations
        .lock()
        .map_err(|_| ToolError::Unsupported {
            tool_name: "TaskStop".to_string(),
            reason: t("cli.agentRuntime.cancellationRegistryUnavailable"),
        })?;
    for descendant in descendants {
        if let Some(token) = registry.get(&descendant.id) {
            token.cancel();
        }
    }
    Ok(())
}

fn panic_payload_text(payload: Box<dyn std::any::Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        return (*message).to_string();
    }
    if let Some(message) = payload.downcast_ref::<String>() {
        return message.clone();
    }
    "unknown panic payload".to_string()
}

fn agent_output_text(output: &serde_json::Value) -> Option<String> {
    let blocks = output.get("content")?.as_array()?;
    let text = blocks
        .iter()
        .filter_map(|block| {
            (block.get("type").and_then(serde_json::Value::as_str) == Some("text"))
                .then(|| block.get("text").and_then(serde_json::Value::as_str))
                .flatten()
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

/// 将 Coordinator 的兼容控制面接到 CLI 已有的 durable Agent runtime。
///
/// 该适配器复用相同的 Agent 定义解析、后台生命周期、pending-message 唤醒和
/// cancellation token；Coordinator 不会创建第二套执行线程或状态存储。
#[async_trait::async_trait]
impl poem_agent::CoordinatorRuntime for CliAgentRuntime {
    async fn launch_worker(
        &self,
        request: poem_agent::CoordinatorLaunchRequest,
    ) -> Result<poem_agent::CoordinatorRuntimeLaunch, String> {
        let definition = crate::runtime::load_agent_definitions_for_runtime(&self.context)
            .into_iter()
            .find(|definition| definition.agent_type == request.agent_type)
            .ok_or_else(|| {
                format!(
                    "Coordinator Agent definition not found: {}",
                    request.agent_type
                )
            })?;
        let launch_request = AgentLaunchRequest {
            name: request.worker_id.clone(),
            agent_type: definition.agent_type.clone(),
            agent_definition: Some(definition.clone()),
            description: request.description,
            prompt: request.prompt,
            run_in_background: true,
            // 子 Agent 从同一个 CliContext 解析主 Agent 的模型与 API 配置。
            model: None,
            allowed_tools: definition.tools.clone(),
            disallowed_tools: definition.disallowed_tools.clone(),
            team_name: None,
            mode: definition.permission_mode.clone(),
            isolation: definition.isolation.clone(),
            cwd: Some(self.context.workspace_root.display().to_string()),
            is_fork: false,
            query_source: Some("coordinator".to_string()),
            use_exact_tools: false,
            inherits_model: false,
            api_profile: None,
            fork_context_messages: Vec::new(),
            fork_prompt_messages: Vec::new(),
            fork_system_prompt_override: None,
            fork_exact_tool_names: Vec::new(),
            fork_parent_is_non_interactive_session: Some(true),
            effort: None,
            fork_parent_thinking_config: None,
        };
        let output =
            AgentRuntime::launch_agent(self, &launch_request).map_err(|error| error.to_string())?;
        let runtime_id = output
            .output
            .get("agentId")
            .and_then(serde_json::Value::as_str)
            .unwrap_or(request.worker_id.as_str())
            .to_string();
        Ok(poem_agent::CoordinatorRuntimeLaunch {
            task_id: Some(runtime_id),
        })
    }

    async fn continue_worker(&self, worker_id: &str, message: String) -> Result<(), String> {
        let _io = crate::session_agent_state::session_io_guard();
        self.require_current().map_err(|e| e.to_string())?;
        let agent_id = AgentId::new(worker_id.to_string()).map_err(|error| error.to_string())?;
        self.control_plane
            .queue_pending(
                format!("coordinator-continue:{worker_id}:{}", uuid::Uuid::new_v4()),
                format!("coordinator-message:{}", uuid::Uuid::new_v4()),
                &agent_id,
                message,
            )
            .map_err(|error| error.to_string())
    }

    async fn stop_worker(&self, worker_id: &str) -> Result<(), String> {
        self.stop_agent_runtime(worker_id)
            .map_err(|error| error.to_string())
    }
}

fn persist_cancelled_agent_task(
    task_manager: &Arc<Mutex<TaskManager>>,
    task_snapshot_path: &std::path::Path,
    task_id: &TaskId,
) -> Result<(), String> {
    let mut manager = task_manager
        .lock()
        .map_err(|_| t("agent.taskManagerLockFailed"))?;
    let status = manager
        .get(task_id)
        .map(|task| task.status)
        .ok_or_else(|| {
            t_with_params(
                "cli.agentRuntime.cancelledTaskMissing",
                &[("taskId", task_id.as_str())],
            )
        })?;
    if status == poem_task::TaskStatus::Stopped {
        return Ok(());
    }
    if !matches!(
        status,
        poem_task::TaskStatus::Running | poem_task::TaskStatus::Paused
    ) {
        return Err(t_with_params(
            "cli.agentRuntime.cancelledTaskAlreadyFinal",
            &[
                ("task", task_id.as_str()),
                ("status", status.as_legacy_str()),
            ],
        ));
    }
    let previous = manager.clone();
    manager
        .stop(task_id, Duration::from_secs(5))
        .map_err(|error| error.to_string())?;
    if let Err(error) = manager.save_snapshot(task_snapshot_path) {
        manager.restore_memory(previous);
        return Err(error.to_string());
    }
    Ok(())
}

impl AgentRuntime for CliAgentRuntime {
    fn stop_agent(&self, agent_id: &str) -> Result<(), ToolError> {
        authorize_agent_stop_scope(
            self.context.agent_worker_name.as_deref(),
            &self.control_plane,
            agent_id,
        )?;
        self.stop_agent_runtime(agent_id)
    }
    fn launch_agent(&self, request: &AgentLaunchRequest) -> Result<AgentLaunchOutput, ToolError> {
        self.launch_agent_with_trace_context(request, None)
    }

    fn launch_agent_with_trace_context(
        &self,
        request: &AgentLaunchRequest,
        trace_context: Option<&TraceContext>,
    ) -> Result<AgentLaunchOutput, ToolError> {
        self.launch_agent_with_execution_context(request, trace_context, None)
    }

    fn launch_agent_with_execution_context(
        &self,
        request: &AgentLaunchRequest,
        trace_context: Option<&TraceContext>,
        context_id: Option<&str>,
    ) -> Result<AgentLaunchOutput, ToolError> {
        let launch_io = crate::session_agent_state::session_io_guard();
        self.require_current()?;
        // Reject an outside `cwd` before anything is registered. It is never rewritten.
        resolve_agent_launch_cwd(&self.context.workspace_root, request.cwd.as_deref())?;
        if request.prompt.trim().is_empty() {
            return Err(ToolError::InvalidInput {
                reason: t("cli.agentRuntime.promptMustContainTask"),
            });
        }
        let request = self.request_with_unique_name(request)?;
        // Resolve before registration: an unknown or disabled provider must not
        // create a worker that silently executes on the parent's credentials.
        let mut request = request;
        if let Some(selector) = request.api_profile.as_deref() {
            let profiles = poem_config::api_profiles::load_agent_api_profiles()
                .map_err(|reason| ToolError::InvalidInput { reason })?;
            request.api_profile = Some(
                poem_config::api_profiles::resolve_agent_api_profile(&profiles, selector)
                    .map_err(|reason| ToolError::InvalidInput { reason })?
                    .id
                    .clone(),
            );
        }
        let mut checked_context = (*self.context).clone();
        apply_agent_api_selection(
            &self.context,
            &mut checked_context,
            Some(&request),
            &AgentApiSelection::default(),
        )
        .map_err(|reason| ToolError::InvalidInput { reason })?;
        // `isolation:"worktree"` runs the child in a dedicated git worktree. Creation
        // fails closed (no fallback to the shared tree) and happens before registration.
        if request.isolation.as_deref() == Some("worktree") && request.run_in_background {
            return Err(ToolError::InvalidInput {
                reason: "isolation:\"worktree\" is supported for foreground agents only; run_in_background cannot report the worktree path on completion yet".into(),
            });
        }
        let worktree_lease = if request.isolation.as_deref() == Some("worktree") {
            Some(crate::agent_worktree::AgentWorktreeLease::create(
                &self.context.workspace_root,
                &request.name,
            )?)
        } else {
            None
        };
        let request = match worktree_lease.as_ref() {
            Some(lease) => AgentLaunchRequest {
                cwd: Some(lease.child_cwd().display().to_string()),
                ..request
            },
            None => request,
        };
        let mut agent_metric_guard = runtime_metrics().agent_guard();
        let agent_trace_context = trace_context.map(TraceContext::child_span);
        let agent_span = agent_trace_context.as_ref().map(|trace_context| {
            tracing::info_span!(
                "agent.launch",
                trace_id = %trace_context.trace_id,
                span_id = %trace_context.parent_span_id,
                agent_name = %request.name,
                agent_type = %request.agent_type,
                background = request.run_in_background,
                context_id = context_id.unwrap_or(""),
            )
        });
        let _agent_span_guard = agent_span.as_ref().map(tracing::Span::enter);
        if request.run_in_background {
            let (agent_id, _task_id, output_file) =
                self.register_background_lifecycle(&request, context_id)?;
            let output_file =
                output_file.unwrap_or_else(|| format!("{}.output", agent_id.as_str()));
            self.spawn_background_worker(
                request.clone(),
                agent_id.clone(),
                _task_id,
                agent_trace_context,
                context_id.map(ToString::to_string),
                false,
            );
            agent_metric_guard.mark_ok();
            let mut output = serde_json::json!({
                "isAsync": true,
                "status": "async_launched",
                "agentId": agent_id.as_str(),
                "description": request.description,
                "prompt": request.prompt,
                "outputFile": output_file,
                "canReadOutputFile": self.output_store.is_some()
            });
            insert_agent_child_model_report(&mut output, &self.context, &request);
            return Ok(AgentLaunchOutput {
                output,
                progress_message: "agent:started:background".to_string(),
            });
        }

        let agent_id =
            AgentId::new(request.name.clone()).map_err(|error| ToolError::InvalidInput {
                reason: t_with_params("agent.invalidId", &[("error", &error.to_string())]),
            })?;
        self.control_plane
            .launch(
                format!("agent-foreground-launch:{}", agent_id.as_str()),
                self.parent_agent_id().as_ref(),
                agent_spec_from_launch_request(&request, agent_id.clone()),
            )
            .map_err(|error| ToolError::InvalidInput {
                reason: t_with_params(
                    "cli.registerForegroundAgentLifecycleFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        // 前台子代理同样必须可取消：登记到 active_cancellations 让 TaskStop 能找到，
        // 并把父查询的工具控制桥接到子查询的取消令牌。
        let cancellation = CancellationToken::new();
        if let Ok(mut active) = self.active_cancellations.lock() {
            active.insert(agent_id.clone(), cancellation.clone());
        }
        let foreground_cancel_done = Arc::new(AtomicBool::new(false));
        let _foreground_cancel_guard = ForegroundAgentCancellationGuard {
            active: self.active_cancellations.clone(),
            agent_id: agent_id.clone(),
            done: foreground_cancel_done.clone(),
        };
        if let Some(tool_control) = CURRENT_AGENT_TOOL_CONTROL.with(|slot| slot.borrow().clone()) {
            spawn_tool_control_bridge(
                tool_control,
                cancellation.clone(),
                foreground_cancel_done.clone(),
            );
        }
        let (mut query_control, _deadline_guard) = arm_agent_wall_time_deadline_with_token(
            self.control_plane.clone(),
            agent_id.clone(),
            cancellation.clone(),
        );
        if let Some(context_id) = context_id {
            query_control = query_control.with_context_id(context_id);
        }
        drop(launch_io);
        let completed = match run_subagent_query_and_finalize(
            &self.context,
            &self.executor,
            &request,
            &agent_id,
            true,
            None,
            agent_trace_context,
            query_control,
            Some(self.control_plane.as_ref()),
        ) {
            Ok(completed) => completed,
            Err(error) => {
                let _io = crate::session_agent_state::session_io_guard();
                self.require_current()?;
                if cancellation.is_cancelled() {
                    self.control_plane
                        .cancel(
                            format!("agent-foreground-cancelled:{}", agent_id.as_str()),
                            &agent_id,
                        )
                        .map_err(|error| ToolError::InvalidInput {
                            reason: error.to_string(),
                        })?;
                }
                let settled = self
                    .control_plane
                    .settle_worker(
                        format!("agent-foreground-failed:{}", agent_id.as_str()),
                        &agent_id,
                        Err(error.to_string()),
                    )
                    .map_err(|error| ToolError::InvalidInput {
                        reason: error.to_string(),
                    })?;
                if settled.status == poem_agent::AgentStatus::Cancelled {
                    return Err(ToolError::Cancelled);
                }
                // The lease drops here and applies the same keep-if-changed rule.
                return Err(ToolError::InvalidInput {
                    reason: t_with_params(
                        "cli.subagentForegroundQueryFailed",
                        &[("error", &error.to_string())],
                    ),
                });
            }
        };
        let worktree_outcome = worktree_lease.map(|lease| lease.finish());
        let _io = crate::session_agent_state::session_io_guard();
        self.require_current()?;
        if cancellation.is_cancelled() {
            self.control_plane
                .cancel(
                    format!("agent-foreground-cancelled:{}", agent_id.as_str()),
                    &agent_id,
                )
                .map_err(|error| ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
        }
        let settled = self
            .control_plane
            .settle_worker(
                format!("agent-foreground-complete:{}", agent_id.as_str()),
                &agent_id,
                Ok(Some(completed.output.to_string())),
            )
            .map_err(|error| ToolError::Unsupported {
                tool_name: "Agent".to_string(),
                reason: t_with_params(
                    "cli.subagentForegroundLifecycleFinalizeFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        if settled.status == poem_agent::AgentStatus::Cancelled {
            return Err(ToolError::Cancelled);
        }
        if settled.status != poem_agent::AgentStatus::Finished {
            return Err(ToolError::InvalidInput {
                reason: "Agent execution no longer owns its durable running state".into(),
            });
        }

        agent_metric_guard.mark_ok();
        let mut output = serde_json::from_str(&settled.output).unwrap_or_else(|_| serde_json::json!({
            "content":[{"type":"text","text":settled.output}],"status":"completed","agentId":agent_id.as_str()
        }));
        insert_agent_child_model_report(&mut output, &self.context, &request);
        if let Some(crate::agent_worktree::WorktreeOutcome::Kept {
            path,
            branch,
            reason,
        }) = worktree_outcome
        {
            let note = format!(
                "\n\n[worktree kept: {reason}] path: {} branch: {branch}",
                path.display()
            );
            if let Some(blocks) = output
                .get_mut("content")
                .and_then(serde_json::Value::as_array_mut)
                && let Some(text) = blocks
                    .iter_mut()
                    .find(|block| {
                        block.get("type").and_then(serde_json::Value::as_str) == Some("text")
                    })
                    .and_then(|block| block.get_mut("text"))
            {
                let existing = text.as_str().unwrap_or_default().to_string();
                *text = serde_json::Value::String(format!("{existing}{note}"));
            }
            if let Some(object) = output.as_object_mut() {
                object.insert(
                    "worktree".to_string(),
                    serde_json::json!({
                        "path": path.display().to_string(),
                        "branch": branch,
                        "kept": true,
                        "reason": reason,
                    }),
                );
            }
        }
        Ok(AgentLaunchOutput {
            output,
            progress_message: "agent:completed".to_string(),
        })
    }

    fn launch_agent_with_execution_context_and_control(
        &self,
        request: &AgentLaunchRequest,
        trace_context: Option<&TraceContext>,
        context_id: Option<&str>,
        control: Option<&poem_tools::ToolExecutionControl>,
    ) -> Result<AgentLaunchOutput, ToolError> {
        let previous = CURRENT_AGENT_TOOL_CONTROL.with(|slot| slot.replace(control.cloned()));
        let result = self.launch_agent_with_execution_context(request, trace_context, context_id);
        CURRENT_AGENT_TOOL_CONTROL.with(|slot| {
            slot.replace(previous);
        });
        result
    }
}

/// TaskStop is model-callable, so a child Agent may stop only its own descendants.
/// CoordinatorRuntime::stop_worker uses the internal lifecycle path directly and
/// retains the coordinator's existing session-level authority.
fn authorize_agent_stop_scope(
    caller_name: Option<&str>,
    control_plane: &DurableAgentControlPlane,
    target_name: &str,
) -> Result<(), ToolError> {
    let Some(caller_name) = caller_name else {
        // The main session owns the session-wide task controls; target validation and
        // active-worker checks remain in stop_agent_runtime.
        return Ok(());
    };
    let caller = AgentId::new(caller_name.to_string()).map_err(|_| ToolError::InvalidInput {
        reason: "TaskStop caller identity is invalid for this agent session".to_string(),
    })?;
    let target =
        AgentId::new(target_name.to_string()).map_err(|error| ToolError::InvalidInput {
            reason: t_with_params("agent.invalidId", &[("error", &error.to_string())]),
        })?;
    let descendants = control_plane
        .list_descendants(Some(&caller))
        .map_err(|error| ToolError::InvalidInput {
            reason: t_with_params(
                "agent.supervisorStateReadFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    if descendants.iter().any(|agent| agent.id == target) {
        Ok(())
    } else {
        Err(ToolError::InvalidInput {
            reason: "TaskStop target is outside the caller's agent subtree".to_string(),
        })
    }
}

/// 后台子代理生命周期：首轮 query + 在 tool-round 边界消费 `SendMessage` pending 消息（对齐 TS resume）。
fn run_background_agent_lifecycle(
    context: &CliContext,
    executor: &SubagentQueryExecutor,
    control_plane: &DurableAgentControlPlane,
    request: &AgentLaunchRequest,
    agent_id: &AgentId,
    trace_context: Option<TraceContext>,
    query_control: QueryControl,
    recovering: bool,
) -> Result<AgentQueryRound, CliError> {
    const MAILBOX_IDLE_GRACE: Duration = Duration::from_millis(250);

    let mut mailbox = control_plane.subscribe_mailbox(agent_id);
    // A queued follow-up is already the instruction for the resumed turn. Running
    // a generic continuation first can repeat the old task and spends an extra
    // provider round before the caller's new instruction is even visible.
    // Fresh launches always execute their original prompt before mailbox updates.
    let first_delivery = if recovering
        && load_subagent_history(context, &subagent_session_id(context, agent_id)?)?.is_some()
    {
        control_plane
            .lease_next_pending(
                format!(
                    "lease-pending:{}:{}",
                    agent_id.as_str(),
                    uuid::Uuid::new_v4()
                ),
                agent_id,
            )
            .map_err(|error| CliError::Config {
                reason: t_with_params("agent.durableLeaseFailed", &[("error", &error.to_string())]),
            })?
    } else {
        None
    };
    let first_request = first_delivery.as_ref().map(|delivery| AgentLaunchRequest {
        prompt: delivery.content.clone(),
        ..request.clone()
    });
    let mut round = run_subagent_query_and_finalize_with_delivery(
        context,
        executor,
        first_request.as_ref().unwrap_or(request),
        agent_id,
        true,
        None,
        trace_context.clone(),
        query_control.clone(),
        Some(control_plane),
        first_delivery
            .as_ref()
            .map(|delivery| delivery.message_id.as_str()),
    )?;
    if let Some(delivery) = first_delivery {
        acknowledge_agent_delivery(control_plane, agent_id, &delivery.message_id)?;
    }

    loop {
        if !mailbox.is_current() {
            break;
        }
        let delivery = control_plane
            .lease_next_pending(
                format!(
                    "lease-pending:{}:{}",
                    agent_id.as_str(),
                    uuid::Uuid::new_v4()
                ),
                agent_id,
            )
            .map_err(|error| CliError::Config {
                reason: t_with_params("agent.durableLeaseFailed", &[("error", &error.to_string())]),
            })?;
        let Some(delivery) = delivery else {
            if mailbox.wait_timeout(MAILBOX_IDLE_GRACE) {
                continue;
            }
            break;
        };
        let resume_request = AgentLaunchRequest {
            prompt: delivery.content.clone(),
            ..request.clone()
        };
        let previous_usage = round.usage;
        round = run_subagent_query_and_finalize_with_delivery(
            context,
            executor,
            &resume_request,
            agent_id,
            false,
            Some(round.history),
            trace_context.clone(),
            query_control.clone(),
            Some(control_plane),
            Some(&delivery.message_id),
        )?;
        acknowledge_agent_delivery(control_plane, agent_id, &delivery.message_id)?;
        round.usage = previous_usage.saturating_add(round.usage);
    }
    Ok(round)
}

fn acknowledge_agent_delivery(
    control_plane: &DurableAgentControlPlane,
    agent_id: &AgentId,
    message_id: &str,
) -> Result<(), CliError> {
    control_plane
        .ack_worker_pending(
            format!(
                "ack-pending:{}:{}:{}",
                agent_id.as_str(),
                message_id,
                uuid::Uuid::new_v4()
            ),
            agent_id,
            message_id,
        )
        .map_err(|error| CliError::Config {
            reason: t_with_params("agent.durableAckFailed", &[("error", &error.to_string())]),
        })
}

fn run_subagent_query_and_finalize(
    context: &CliContext,
    executor: &SubagentQueryExecutor,
    request: &AgentLaunchRequest,
    agent_id: &AgentId,
    preload_agent_skills: bool,
    previous_history: Option<Vec<Message>>,
    trace_context: Option<TraceContext>,
    query_control: QueryControl,
    control_plane: Option<&DurableAgentControlPlane>,
) -> Result<AgentQueryRound, CliError> {
    run_subagent_query_and_finalize_with_delivery(
        context,
        executor,
        request,
        agent_id,
        preload_agent_skills,
        previous_history,
        trace_context,
        query_control,
        control_plane,
        None,
    )
}

fn run_subagent_query_and_finalize_with_delivery(
    context: &CliContext,
    executor: &SubagentQueryExecutor,
    request: &AgentLaunchRequest,
    agent_id: &AgentId,
    preload_agent_skills: bool,
    previous_history: Option<Vec<Message>>,
    trace_context: Option<TraceContext>,
    query_control: QueryControl,
    control_plane: Option<&DurableAgentControlPlane>,
    initial_delivery: Option<&str>,
) -> Result<AgentQueryRound, CliError> {
    let start_time_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;

    let prompt_messages = vec![Message::text(MessageRole::User, request.prompt.clone())];
    let plan = plan_agent_subagent_context(AgentSubagentContextInput {
        request: request.clone(),
        prompt_messages,
        parent_is_non_interactive_session: Some(true),
        parent_thinking_config: None,
    });

    let session_id = subagent_session_id(context, agent_id)?;

    let mut child_context = context_for_agent_launch(context, request, &plan);
    child_context.agent_round_mailbox = control_plane.map(|plane| {
        Arc::new(AgentRoundMailbox::new(
            plane.clone(),
            agent_id.clone(),
            initial_delivery,
        ))
    });
    // Read at each follow-up boundary, rather than capturing the launch model
    // forever. The per-agent choice survives GUI/session reconstruction.
    let selection = if context.config.contains_key("sessionAgentTasksSessionId") {
        let handles = crate::runtime::runtime_agent_session_handles(context, &session_id)?;
        agent_api_selection_in_session(&handles, agent_id)
            .map_err(|reason| CliError::Config { reason })?
    } else {
        AgentApiSelection::default()
    };
    apply_agent_api_selection(context, &mut child_context, Some(request), &selection)
        .map_err(|reason| CliError::Config { reason })?;
    let (mut history, restored_from_disk) = match previous_history {
        Some(history) => (history, false),
        None => match load_subagent_history(context, &session_id)?
            .or(load_subagent_history(&child_context, &session_id)?)
        {
            Some(history) => (history, true),
            None => (
                remove_current_agent_prompt_from_history(plan.initial_messages, &request.prompt),
                false,
            ),
        },
    };
    if preload_agent_skills && !restored_from_disk {
        history.extend(agent_skill_preload_messages(&child_context, request)?);
    }
    validate_agent_skill_preload_history(&child_context, &history)?;
    if let Some(parent_session_id) = context
        .config
        .get("agentTranscriptParentSessionId")
        .or_else(|| context.config.get("currentSessionId"))
    {
        crate::subagent_transcript::save_owner_in_sessions(
            &subagent_storage_root(context),
            session_id.as_str(),
            parent_session_id,
            context
                .config
                .get("agentSessionGeneration")
                .map(String::as_str),
        )
        .map_err(|reason| CliError::Config { reason })?;
    }
    let journal = Arc::new(Mutex::new(
        crate::subagent_transcript::AgentEventJournal::open_in_sessions(
            &subagent_storage_root(context),
            session_id.as_str(),
            &request.prompt,
            &history,
            context
                .config
                .get("agentTranscriptParentSessionId")
                .or_else(|| context.config.get("currentSessionId"))
                .map(String::as_str),
            context
                .config
                .get("agentSessionGeneration")
                .map(String::as_str),
        )
        .map_err(|reason| CliError::Config { reason })?,
    ));
    validate_required_agent_mcp_servers_with_control(&child_context, request, &query_control)?;
    let query_trace_context = trace_context.map(|trace_context| trace_context.child_span());
    let query_span = query_trace_context.as_ref().map(|trace_context| {
        tracing::info_span!(
            "agent.query_round",
            trace_id = %trace_context.trace_id,
            span_id = %trace_context.parent_span_id,
            agent_id = %agent_id.as_str(),
            session_id = %session_id.as_str(),
        )
    });
    let _query_span_guard = query_span.as_ref().map(tracing::Span::enter);
    let (query_control, reservation) = match control_plane {
        Some(control_plane) => {
            let (query_control, reservation) = reserve_agent_query_budget(
                control_plane,
                &child_context,
                agent_id,
                &history,
                &request.prompt,
                query_control,
            )?;
            (query_control, Some(reservation))
        }
        None => (query_control, None),
    };
    let mut budget_guard = AgentBudgetRoundGuard {
        plane: control_plane,
        agent: agent_id,
        reservation: reservation.as_ref(),
        reconciled: false,
    };
    let journal_error = Arc::new(Mutex::new(None::<String>));
    let observed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let journal_callback = journal.clone();
    let error_callback = journal_error.clone();
    let observed_callback = observed.clone();
    let cancellation = query_control.cancellation_token.clone();
    // Save completed messages/tool results while the query is running. A stop
    // must retain the instruction and operations needed to resume this worker.
    let mut checkpoint = history.clone();
    checkpoint.push(Message::text(MessageRole::User, &request.prompt));
    let checkpoint = Arc::new(Mutex::new(checkpoint));
    let checkpoint_context = context.clone();
    let checkpoint_session = session_id.clone();
    let callback = Arc::new(move |event: &QueryEvent| {
        observed_callback.fetch_add(1, Ordering::Relaxed);
        let result = journal_callback
            .lock()
            .map_err(|_| t("cli.agentRuntime.agentHistoryLockPoisoned"))
            .and_then(|mut journal| journal.append(crate::subagent_transcript::event_json(event)))
            .and_then(|_| {
                if matches!(
                    event,
                    QueryEvent::Message { .. }
                        | QueryEvent::ToolFinished { .. }
                        | QueryEvent::ContextCompacted { .. }
                ) {
                    let mut history = checkpoint
                        .lock()
                        .map_err(|_| "Agent checkpoint lock poisoned".to_string())?;
                    crate::runtime::append_query_events_to_history(
                        &mut history,
                        std::slice::from_ref(event),
                    );
                    save_subagent_history(&checkpoint_context, &checkpoint_session, &history)
                        .map_err(|error| error.to_string())?;
                }
                Ok(())
            });
        if let Err(error) = result {
            if let Ok(mut current) = error_callback.lock() {
                *current = Some(error);
            }
            cancellation.cancel();
        }
    });
    let query_result = executor.run_query_with_callback(
        &child_context,
        session_id.clone(),
        &request.prompt,
        history,
        query_trace_context,
        query_control,
        callback,
    );
    // A journal write failure cancels the stream to prevent loss of history.
    // Keep that storage failure visible rather than treating it as a user stop.
    if let Some(reason) = journal_error.lock().ok().and_then(|error| error.clone()) {
        return Err(CliError::Config { reason });
    }
    let (events, history) = match query_result {
        Ok(result) => result,
        Err(error) => {
            if let Ok(mut journal) = journal.lock() {
                let _ = journal
                    .append(serde_json::json!({"type":if matches!(error, CliError::Cancelled) {"round_cancelled"} else {"round_failed"},"code":error.error_code(),"message":error.to_string()}));
            }
            return Err(error);
        }
    };
    // Test/embedded executors may provide only a completed event collection.
    if observed.load(Ordering::Relaxed) == 0 {
        for event in &events {
            journal
                .lock()
                .map_err(|_| CliError::Config {
                    reason: t("cli.agentRuntime.agentHistoryLockPoisoned"),
                })?
                .append(crate::subagent_transcript::event_json(event))
                .map_err(|reason| CliError::Config { reason })?;
        }
    }
    // Persist before MCP validation and accounting: failed rounds also have history.
    save_subagent_history(context, &session_id, &history)?;
    if let Some((message, error_type)) = events.iter().find_map(|event| match event {
        QueryEvent::Error {
            message,
            error_type,
        } => Some((message, error_type)),
        _ => None,
    }) {
        journal
            .lock()
            .map_err(|_| CliError::Config {
                reason: t("cli.agentRuntime.agentHistoryLockPoisoned"),
            })?
            .append(serde_json::json!({"type":if error_type == "cancelled" {"round_cancelled"} else {"round_failed"},"errorType":error_type,"message":message}))
            .map_err(|reason| CliError::Config { reason })?;
        if error_type == "cancelled" {
            return Err(CliError::Cancelled);
        }
        if error_type == "timeout" || error_type == "timed_out" {
            return Err(CliError::TimedOut);
        }
        return Err(CliError::Config {
            reason: message.clone(),
        });
    }
    // Progress messages are status updates, not evidence that a tool was
    // actually invoked. Track tool ids and names separately: an MCP agent is
    // only complete after an actual `mcp__...` call, not after Read/Bash or a
    // model-control event. Keep failed MCP calls as evidence of an attempted
    // invocation so their real error can be surfaced to the user.
    let (tool_event_count, mcp_tool_event_count, mcp_tool_error) = {
        let mut tool_ids = std::collections::HashSet::new();
        let mut mcp_tool_ids = std::collections::HashSet::new();
        let mut tool_names = std::collections::HashMap::new();
        let mut mcp_tool_error = None;
        for event in &events {
            match event {
                QueryEvent::ToolStarted { tool_use } => {
                    let id = tool_use.id.as_str().to_owned();
                    tool_ids.insert(id.clone());
                    tool_names.insert(id.clone(), tool_use.name.clone());
                }
                QueryEvent::ToolFailed {
                    tool_use_id, error, ..
                } => {
                    tool_ids.insert(tool_use_id.as_str().to_owned());
                    let is_mcp = tool_names
                        .get(tool_use_id.as_str())
                        .is_some_and(|name| name.starts_with("mcp__") || name == "McpCall")
                        || error.to_ascii_lowercase().contains("mcp")
                        || error.to_ascii_lowercase().contains("json-rpc");
                    if is_mcp {
                        mcp_tool_ids.insert(tool_use_id.as_str().to_owned());
                        if mcp_tool_error.is_none() {
                            mcp_tool_error = Some(error.clone());
                        }
                    }
                }
                QueryEvent::ToolFinished { result } => {
                    let id = result.tool_use_id.as_str().to_owned();
                    tool_ids.insert(id.clone());
                    if tool_names
                        .get(result.tool_use_id.as_str())
                        .is_some_and(|name| name.starts_with("mcp__") || name == "McpCall")
                    {
                        mcp_tool_ids.insert(id);
                        if result.is_error && mcp_tool_error.is_none() {
                            mcp_tool_error = Some(result.content.clone());
                        }
                    }
                }
                QueryEvent::ToolProgress { .. } | QueryEvent::ThinkingDelta { .. } => {}
                _ => {}
            }
        }
        (tool_ids.len(), mcp_tool_ids.len(), mcp_tool_error)
    };
    // An MCP-specialized agent is only successful after it has actually
    // executed at least one MCP tool. A language-model-only reply must not be
    // reported as `completed`, otherwise the GUI shows a successful worker
    // while no external application or MCP operation happened.
    if request
        .agent_definition
        .as_ref()
        .is_some_and(|definition| !definition.required_mcp_servers.is_empty())
        && mcp_tool_event_count == 0
    {
        let server_names = request
            .agent_definition
            .as_ref()
            .map(|definition| definition.required_mcp_servers.join(", "))
            .unwrap_or_else(|| t("cli.agentRuntime.requiredMcpFallback"));
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.agentRuntime.mcpAgentNoToolExecuted",
                &[("servers", &server_names)],
            ),
        });
    }
    if request
        .agent_definition
        .as_ref()
        .is_some_and(|definition| !definition.required_mcp_servers.is_empty())
        && let Some(error) = mcp_tool_error
    {
        let server_names = request
            .agent_definition
            .as_ref()
            .map(|definition| definition.required_mcp_servers.join(", "))
            .unwrap_or_else(|| t("cli.agentRuntime.requiredMcpFallback"));
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.agentRuntime.mcpToolExecutionFailed",
                &[
                    ("servers", &server_names),
                    (
                        "error",
                        &if error.trim().is_empty() {
                            t("cli.agentRuntime.mcpServerReturnedError")
                        } else {
                            error.to_string()
                        },
                    ),
                ],
            ),
        });
    }
    let thinking_event_count = events
        .iter()
        .filter(|event| matches!(event, QueryEvent::ThinkingDelta { .. }))
        .count();
    println!(
        "[agent-runtime] subagent={} query events={} thinking_events={} tool_events={} mcp_tool_events={} allowed_tools={:?} disallowed_tools={:?} cwd={}",
        agent_id.as_str(),
        events.len(),
        thinking_event_count,
        tool_event_count,
        mcp_tool_event_count,
        child_context
            .capability_policy
            .as_ref()
            .and_then(|policy| policy.allowed_tools.as_ref()),
        child_context
            .capability_policy
            .as_ref()
            .map(|policy| &policy.disallowed_tools),
        child_context.workspace_root.display(),
    );
    let (messages, usage) = query_events_to_protocol_messages(&events);
    // 对账只负责如实记账。超出预算不再丢弃已完成的成果（模型请求已经花掉了这些 token，
    // 丢掉结果既不退钱也浪费整段分析）；只有对账本身失败（找不到 agent、日志写入失败等）才报错。
    let mut budget_exceeded = false;
    if let (Some(control_plane), Some(reservation)) = (control_plane, reservation.as_ref()) {
        match control_plane.reconcile_reservation(
            format!("agent-budget-reconcile:{}", reservation.id),
            reservation.id.clone(),
            agent_id,
            usage.total_tokens(),
            usage.cost_usd(&child_context),
        ) {
            Ok(outcome) => budget_exceeded = outcome.over_budget,
            Err(error) => {
                return Err(CliError::Config {
                    reason: t_with_params(
                        "agent.budgetReconcileFailed",
                        &[("error", &error.to_string())],
                    ),
                });
            }
        }
    }
    if budget_exceeded {
        tracing::warn!(
            agent_id = %agent_id.as_str(),
            total_tokens = usage.total_tokens(),
            "agent finished over its budget; result kept, further requests are blocked"
        );
    }
    budget_guard.reconciled = true;
    let normalized =
        protocol_messages_to_finalize_json(&messages, usage.input_tokens, usage.output_tokens);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;

    let finalized = finalize_agent_tool_like_ts(
        &normalized,
        agent_id.as_str(),
        &AgentFinalizeMetadata {
            prompt: request.prompt.clone(),
            agent_type: request.agent_type.clone(),
            start_time_ms,
        },
        now_ms,
    )
    .map_err(|error| CliError::Config {
        reason: error.to_string(),
    })?;

    let mut output = finalized.output;
    if let Some(object) = output.as_object_mut() {
        // Keep the completion contract truthful.  In particular, an MCP
        // specialist must never be marked completed merely because the model
        // returned text: the preflight above only proves that a transport can
        // initialize, while this query must contain an actual tool event.
        object.insert("status".to_string(), serde_json::json!("completed"));
        if budget_exceeded {
            object.insert("budgetExceeded".to_string(), serde_json::json!(true));
            object.insert(
                "budgetNote".to_string(),
                serde_json::json!(t_with_params(
                    "agent.budgetExceededResultKept",
                    &[("tokens", &usage.total_tokens().to_string())],
                )),
            );
        }
        object.insert("prompt".to_string(), serde_json::json!(request.prompt));
        object.insert(
            "totalToolUseCount".to_string(),
            serde_json::json!(tool_event_count as u64),
        );
    }

    journal
        .lock()
        .map_err(|_| CliError::Config {
            reason: t("cli.agentRuntime.agentHistoryLockPoisoned"),
        })?
        .append(serde_json::json!({"type":"round_finished"}))
        .map_err(|reason| CliError::Config { reason })?;
    if let Some(mailbox) = &child_context.agent_round_mailbox {
        mailbox
            .acknowledge()
            .map_err(|reason| CliError::Config { reason })?;
    }
    Ok(AgentQueryRound {
        output,
        history,
        usage,
    })
}

fn subagent_session_store(context: &CliContext) -> FileSessionStore {
    FileSessionStore::new(subagent_storage_root(context))
}
fn subagent_storage_root(context: &CliContext) -> PathBuf {
    context
        .config
        .get("agentTranscriptSessionsRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            poem_config::cache_migration::workspace_state_directory(&subagent_history_root(context))
                .join("sessions")
        })
}

fn subagent_history_root(context: &CliContext) -> PathBuf {
    context
        .config
        .get("agentTranscriptWorkspaceRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| context.workspace_root.clone())
}

fn subagent_session_id(context: &CliContext, agent: &AgentId) -> Result<SessionId, CliError> {
    use sha2::{Digest, Sha256};
    let parent = context
        .config
        .get("agentTranscriptParentSessionId")
        .or_else(|| context.config.get("currentSessionId"));
    let safe_legacy_name = agent.as_str().len() <= 120
        && agent.as_str().chars().all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.')
        });
    let name = if parent.is_none() && safe_legacy_name {
        format!("subagent-{}", agent.as_str())
    } else {
        format!(
            "subagent-{:x}",
            Sha256::digest(
                serde_json::to_vec(&(parent, agent.as_str())).map_err(|error| {
                    CliError::Config {
                        reason: error.to_string(),
                    }
                })?
            )
        )
    };
    SessionId::new(name).map_err(|error| CliError::Config {
        reason: error.to_string(),
    })
}

pub fn agent_context_is_current(context: &CliContext) -> bool {
    let parent = context
        .config
        .get("agentTranscriptParentSessionId")
        .or_else(|| context.config.get("currentSessionId"));
    parent.is_none_or(
        |parent| match context.config.get("agentSessionGeneration") {
            Some(epoch) => poem_session::root_registry::generation_is_current(parent, epoch),
            None => !poem_session::root_registry::is_deleted(parent),
        },
    )
}

fn scoped_agent_context(
    context: Arc<CliContext>,
    handles: &crate::session_agent_state::SessionAgentHandles,
) -> Arc<CliContext> {
    let mut context = (*context).clone();
    context.config.insert(
        "sessionAgentTasksSessionId".into(),
        handles.session_id.as_str().into(),
    );
    context.config.insert(
        "sessionAgentTasksRoot".into(),
        handles
            .task_snapshot_path()
            .parent()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
    );
    context
        .config
        .entry("agentTranscriptParentSessionId".into())
        .or_insert_with(|| handles.session_id.as_str().to_string());
    context
        .config
        .entry("agentSessionGeneration".into())
        .or_insert_with(|| handles.generation.clone());
    if let Some(session_dir) = handles.task_snapshot_path().ancestors().find(|p| {
        p.parent()
            .and_then(std::path::Path::file_name)
            .is_some_and(|n| n == "sessions")
    }) {
        if let Some(root) = session_dir.parent() {
            context
                .config
                .entry("agentTranscriptSessionsRoot".into())
                .or_insert_with(|| root.to_string_lossy().into_owned());
        }
    }
    let root = context.workspace_root.to_string_lossy().to_string();
    context
        .config
        .entry("agentTranscriptWorkspaceRoot".into())
        .or_insert(root);
    Arc::new(context)
}

/// Model-facing reads use only the current parent's hashed session, never the
/// GUI's compatibility fallback to an unclaimed legacy transcript.
pub(crate) fn load_scoped_agent_conversation(
    context: &CliContext,
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
) -> Result<Option<Vec<Message>>, CliError> {
    let mut bound = (*scoped_agent_context(Arc::new(context.clone()), handles)).clone();
    bound.config.insert(
        "agentTranscriptParentSessionId".into(),
        handles.session_id.as_str().into(),
    );
    bound
        .config
        .insert("agentSessionGeneration".into(), handles.generation.clone());
    if !handles.is_current() || !agent_context_is_current(&bound) {
        return Err(CliError::Config {
            reason: t("cli.agentRuntime.staleSessionGeneration"),
        });
    }
    let session = subagent_session_id(&bound, agent_id)?;
    load_subagent_history(&bound, &session)
}

/// A committed canonical journal survives a missing/stale projection. Metadata
/// errors must not masquerade as a fresh launch or trigger legacy fallback.
fn subagent_history_exists(
    store: &FileSessionStore,
    session_id: &SessionId,
) -> Result<bool, CliError> {
    for path in [
        store.event_log_path(session_id),
        store.transcript_path(session_id),
    ] {
        if path.try_exists().map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.readSubagentTranscriptFailed",
                &[("error", &error.to_string())],
            ),
        })? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn load_subagent_history(
    context: &CliContext,
    session_id: &SessionId,
) -> Result<Option<Vec<Message>>, CliError> {
    let store = subagent_session_store(context);
    if !subagent_history_exists(&store, session_id)? {
        let events = crate::subagent_transcript::load_events_in_sessions(
            &subagent_storage_root(context),
            session_id.as_str(),
        )
        .map_err(|reason| CliError::Config { reason })?;
        return crate::subagent_transcript::messages_from_events(&events)
            .map_err(|reason| CliError::Config { reason });
    }
    let transcript = store
        .load_transcript(session_id)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.readSubagentTranscriptFailed",
                &[("error", &error.to_string())],
            ),
        })?;
    transcript
        .restored_messages()
        .map(Some)
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.restoreSubagentTranscriptFailed",
                &[("error", &error.to_string())],
            ),
        })
}

fn save_subagent_history(
    context: &CliContext,
    session_id: &SessionId,
    history: &[Message],
) -> Result<(), CliError> {
    let _session_io = crate::session_agent_state::session_io_guard();
    if !agent_context_is_current(context) {
        return Err(CliError::Config {
            reason: t("cli.agentRuntime.parentSessionDeleted"),
        });
    }
    let transcript = Transcript::from_messages(history).map_err(|error| CliError::Config {
        reason: t_with_params(
            "cli.buildSubagentTranscriptFailed",
            &[("error", &error.to_string())],
        ),
    })?;
    subagent_session_store(context)
        .save_transcript(session_id, &transcript)
        .map(|_| ())
        .map_err(|error| CliError::Config {
            reason: t_with_params(
                "cli.writeSubagentTranscriptFailed",
                &[("error", &error.to_string())],
            ),
        })
}

fn remove_current_agent_prompt_from_history(
    mut history: Vec<Message>,
    prompt: &str,
) -> Vec<Message> {
    if history.last().is_some_and(|message| {
        message.role == MessageRole::User && !message.is_meta && message.text_content() == prompt
    }) {
        history.pop();
    }
    history
}

fn agent_skill_preload_messages(
    context: &CliContext,
    request: &AgentLaunchRequest,
) -> Result<Vec<Message>, CliError> {
    let Some(definition) = request.agent_definition.as_ref() else {
        return Ok(Vec::new());
    };
    if definition.skills.is_empty() {
        return Ok(Vec::new());
    }
    let catalog = crate::runtime::load_skill_catalog_for_runtime_with_live_mcp(context);
    let authority = crate::skill_source_guard::CatalogAuthority::capture(context, &catalog);
    definition
        .skills
        .iter()
        .filter_map(|requested_name| {
            let skill = catalog.skills.iter().find(|skill| {
                skill.name.eq_ignore_ascii_case(requested_name)
                    || skill
                        .display_name
                        .as_deref()
                        .is_some_and(|name| name.eq_ignore_ascii_case(requested_name))
            });
            let Some(skill) = skill else {
                tracing::warn!(
                    agent = %definition.agent_type,
                    skill = %requested_name,
                    "{}",
                    t("agent.skillNotFound")
                );
                return None;
            };
            if !skill.is_enabled {
                return Some(Err(CliError::Config {
                    reason: t("cli.agentRuntime.preloadSkillDisabled"),
                }));
            }
            if let Err(error) = poem_tools::SkillInvocationAuthorizer::check(&authority, skill) {
                return Some(Err(CliError::Config {
                    reason: error.to_string(),
                }));
            }
            Some(agent_skill_preload_message(skill))
        })
        .collect()
}

fn agent_skill_preload_message(skill: &poem_skills::Skill) -> Result<Message, CliError> {
    let bytes = serde_json::to_vec(skill).map_err(|_| CliError::Config {
        reason: t("cli.agentRuntime.cannotBindSkillSource"),
    })?;
    let revision = poem_plugins::install_receipt::digest(&bytes);
    let mut message = Message::text(
        MessageRole::User,
        format!(
            "<agent-preloaded-skill name=\"{}\" source-revision=\"{}\">\n{}\n</agent-preloaded-skill>",
            skill.name, revision, skill.injection,
        ),
    );
    message.is_meta = true;
    Ok(message)
}

/// Revalidate host preloads on every resumed query round. Never silently substitute
/// a new package into historical model instructions or delete transcript messages.
fn validate_agent_skill_preload_history(
    context: &CliContext,
    history: &[Message],
) -> Result<(), CliError> {
    crate::runtime::skill_context_authority(context)
        .validate(history)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let preloads = history
        .iter()
        .filter(|message| {
            message.role == MessageRole::User
                && message.content.len() == 1
                && message
                    .text_content()
                    .starts_with("<agent-preloaded-skill name=\"")
                && message.text_content().ends_with("</agent-preloaded-skill>")
        })
        .collect::<Vec<_>>();
    if preloads.is_empty() {
        return Ok(());
    }
    let catalog = crate::runtime::load_skill_catalog_for_runtime_with_live_mcp(context);
    let authority = crate::skill_source_guard::CatalogAuthority::capture(context, &catalog);
    for message in preloads {
        let text = message.text_content();
        let name = text
            .strip_prefix("<agent-preloaded-skill name=\"")
            .and_then(|rest| rest.split_once('"').map(|(name, _)| name))
            .unwrap_or_default();
        let mut matching = catalog.skills.iter().filter(|skill| skill.name == name);
        let skill = matching.next().ok_or_else(|| CliError::Config {
            reason: t("cli.agentRuntime.preloadedSkillRemoved"),
        })?;
        if matching.next().is_some() || !skill.is_enabled {
            return Err(CliError::Config {
                reason: t("cli.agentRuntime.preloadedSkillDisabledAmbiguous"),
            });
        }
        poem_tools::SkillInvocationAuthorizer::check(&authority, skill).map_err(|error| {
            CliError::Config {
                reason: error.to_string(),
            }
        })?;
        if !message.is_meta || agent_skill_preload_message(skill)?.text_content() != text {
            return Err(CliError::Config {
                reason: t("cli.agentRuntime.storedSkillChanged"),
            });
        }
    }
    Ok(())
}

/// Resolve the parent's wire protocol before a child changes its model/context.
/// A model override is not permission to silently switch the gateway protocol.
fn inherited_agent_api_format(context: &CliContext) -> String {
    let api = &context.runtime_config.project.api;
    let model = crate::runtime::effective_model_id_for_context(
        context,
        api.model
            .as_deref()
            .unwrap_or_else(|| poem_utils::model_registry::default_model_id()),
    );
    let provider = api
        .effective_provider_name()
        .unwrap_or(&context.runtime_config.provider);
    poem_api::formats::ResolvedFormat::detect(
        Some(&api.format),
        api.base_url.as_deref().unwrap_or(""),
        provider,
        &model,
    )
    .format
    .as_str()
    .to_string()
}

/// Which model a child runs on and why. `api_model` is `None` when the child
/// keeps the parent's configured model.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AgentChildModelChoice {
    api_model: Option<String>,
    source: &'static str,
    note: Option<String>,
}

/// Explicit per-call choice overrides inheritance. Definitions describe a role;
/// their model defaults must not silently change a newly-created child's model.
fn agent_child_model_choice(
    context: &CliContext,
    request: &AgentLaunchRequest,
) -> AgentChildModelChoice {
    let inherit = |note: Option<String>| AgentChildModelChoice {
        api_model: None,
        source: "parent",
        note,
    };
    if request.inherits_model {
        return inherit(None);
    }
    if let Some(model) = request
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if matches!(model, "sonnet" | "opus" | "haiku") {
            // Aliases map to the first-party ids only for an Anthropic-format parent;
            // for other providers there is no safe mapping, so the child inherits.
            if inherited_agent_api_format(context) == "anthropic"
                && let Some(resolved) = crate::model::resolve_model_alias(model)
            {
                return AgentChildModelChoice {
                    api_model: Some(resolved),
                    source: "call-alias",
                    note: None,
                };
            }
            return inherit(Some(format!(
                "alias '{model}' has no mapping for the parent provider; the subagent inherited the parent model"
            )));
        }
        return AgentChildModelChoice {
            api_model: Some(model.to_string()),
            source: "call-id",
            note: None,
        };
    }
    inherit(None)
}

/// API choices contain only IDs. The selected profile is re-read for each query
/// so credentials never enter durable task metadata and disabled profiles fail closed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentApiSelection {
    /// Some("") explicitly returns to the parent, even after a custom launch.
    pub profile_id: Option<String>,
    pub model: Option<String>,
}

fn apply_agent_api_selection(
    parent: &CliContext,
    child: &mut CliContext,
    request: Option<&AgentLaunchRequest>,
    selection: &AgentApiSelection,
) -> Result<(), String> {
    inherit_agent_api(parent, &mut child.runtime_config.project.api);
    let selector = selection
        .profile_id
        .as_deref()
        .or_else(|| request.and_then(|request| request.api_profile.as_deref()))
        .filter(|id| !id.is_empty());
    let mut profile_name = None;
    let launch_request = if selection.profile_id.is_some() {
        None
    } else {
        request
    };
    if let Some(selector) = selector {
        let profiles = poem_config::api_profiles::load_agent_api_profiles()?;
        let profile = poem_config::api_profiles::resolve_agent_api_profile(&profiles, selector)?;
        child.runtime_config.project.api = profile.api_for_model(None);
        let launch_model =
            launch_request.and_then(|request| agent_child_model_choice(child, request).api_model);
        let model = selection.model.as_deref().or(launch_model.as_deref());
        child.runtime_config.project.api = profile.api_for_model(model);
        profile_name = Some(profile.name.clone());
        if child
            .runtime_config
            .project
            .api
            .model
            .as_deref()
            .is_none_or(|model| model.trim().is_empty())
        {
            return Err("所选供应商没有默认模型，请为子 Agent 指定模型".into());
        }
    } else if let Some(model) = selection.model.as_deref() {
        child.runtime_config.project.api.model = Some(validate_agent_model_override(model)?);
    } else if let Some(request) = launch_request {
        child.runtime_config.project.api.model = agent_child_model_choice(parent, request)
            .api_model
            .or_else(|| parent.runtime_config.project.api.model.clone());
    } else {
        child.runtime_config.project.api.model = parent.runtime_config.project.api.model.clone();
    }
    if let Some(model) = child.runtime_config.project.api.model.as_deref() {
        validate_agent_model_override(model)?;
    }
    let api = &child.runtime_config.project.api;
    child.runtime_config.provider = if selector.is_some() {
        api.provider.as_deref().unwrap_or("openai").to_string()
    } else {
        api.effective_provider_name()
            .unwrap_or(&parent.runtime_config.provider)
            .to_string()
    };
    child.runtime_config_overrides.provider = Some(child.runtime_config.provider.clone());
    child.runtime_config_overrides.base_url = api.base_url.clone();
    child.runtime_config_overrides.api_key = api.api_key.clone();
    child.runtime_config_overrides.model = api.model.clone();
    // A reloaded child context must keep this provider's full settings, including
    // the protocol; a parent's flag-settings API would otherwise overwrite them.
    let settings = child
        .runtime_config_overrides
        .flag_settings
        .get_or_insert_with(Default::default);
    settings.api = api.clone();
    if let Some(name) = profile_name {
        child.config.insert("agentApiProviderName".into(), name);
    } else {
        child.config.remove("agentApiProviderName");
    }
    Ok(())
}

/// Model name the child actually sends to the provider (after per-provider id mapping).
fn agent_child_effective_model(context: &CliContext, choice: &AgentChildModelChoice) -> String {
    let parent_model = context.runtime_config.project.api.model.as_deref();
    let base = choice
        .api_model
        .as_deref()
        .or(parent_model)
        .unwrap_or_else(|| poem_utils::model_registry::default_model_id());
    crate::runtime::effective_model_id_for_context(context, base)
}

/// Adds `model`, `modelSource` and optional `modelNote` to a launch output object.
fn insert_agent_child_model_report(
    output: &mut serde_json::Value,
    context: &CliContext,
    request: &AgentLaunchRequest,
) {
    let choice = agent_child_model_choice(context, request);
    let Some(object) = output.as_object_mut() else {
        return;
    };
    let mut effective = context.clone();
    if apply_agent_api_selection(
        context,
        &mut effective,
        Some(request),
        &AgentApiSelection::default(),
    )
    .is_ok()
    {
        object.insert(
            "provider".into(),
            serde_json::json!(effective.runtime_config.project.api.provider),
        );
        object.insert("profileId".into(), serde_json::json!(request.api_profile));
        object.insert(
            "providerName".into(),
            serde_json::json!(effective.config.get("agentApiProviderName")),
        );
    }
    object.insert(
        "model".into(),
        serde_json::json!(agent_child_effective_model(
            &effective,
            &AgentChildModelChoice {
                api_model: None,
                source: choice.source,
                note: None
            }
        )),
    );
    object.insert(
        "modelSource".to_string(),
        serde_json::Value::String(
            if request.api_profile.is_some() {
                "profile"
            } else {
                choice.source
            }
            .to_string(),
        ),
    );
    if let Some(note) = choice.note {
        object.insert("modelNote".to_string(), serde_json::Value::String(note));
    }
}

fn inherit_agent_api(context: &CliContext, api: &mut poem_config::ApiConfig) {
    api.provider = Some(
        context
            .runtime_config
            .project
            .api
            .effective_provider_name()
            .unwrap_or(&context.runtime_config.provider)
            .to_string(),
    );
    api.format = inherited_agent_api_format(context);
}

fn context_for_agent_launch(
    context: &CliContext,
    request: &AgentLaunchRequest,
    plan: &poem_tools::additional_tools::AgentSubagentContextPlan,
) -> CliContext {
    let mut child = context.clone();
    // A new conversation has not seen the parent's Read results. Even forks
    // start with an empty cache: retained history may have been compacted or
    // filtered, so inheriting its cache could suppress the first real Read.
    child.tool_read_file_state = poem_tools::ToolReadFileState::new();
    child.agent_round_mailbox = None;
    // Main-thread role selection must not replace the child's explicit role/fork prompt.
    child.config.remove("agentType");
    child.agent_is_fork = request.is_fork;
    child.agent_is_background = request.run_in_background;
    child.expected_plugin_command = None;
    child.require_plugin_command_binding = false;
    child.agent_max_turns = request
        .agent_definition
        .as_ref()
        .and_then(|definition| definition.max_turns);
    inherit_agent_api(context, &mut child.runtime_config.project.api);
    child.agent_effort_override = request.effort.clone().or_else(|| {
        request
            .agent_definition
            .as_ref()
            .and_then(|definition| definition.effort.as_ref())
            .map(|effort| match effort {
                poem_agent::AgentEffort::Level(level) => {
                    poem_skills::SkillEffort::Level(level.clone())
                }
                poem_agent::AgentEffort::Tokens(tokens) => {
                    poem_skills::SkillEffort::Numeric(i64::from(*tokens))
                }
            })
    });

    if let Some(model) = agent_child_model_choice(context, request).api_model {
        child.runtime_config.project.api.model = Some(model);
    }

    if let Some(mode) = request
        .mode
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        child.runtime_config.permission_mode =
            restricted_child_permission_mode(&context.runtime_config.permission_mode, mode);
    }

    if let Some(system_prompt) = plan
        .system_prompt_override
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            request
                .agent_definition
                .as_ref()
                .map(|definition| definition.system_prompt.as_str())
                .filter(|value| !value.trim().is_empty())
        })
    {
        child.runtime_config.project.session.system_prompt = Some(system_prompt.to_string());
    }

    // Launch entry validates `request.cwd` and rejects outside paths before any
    // registration, so a rejected path never reaches this point. Falling back to
    // the parent root here only covers requests that carry no cwd.
    child.workspace_root =
        resolve_agent_launch_cwd(&context.workspace_root, request.cwd.as_deref())
            .unwrap_or_else(|_| context.workspace_root.clone());
    if plan
        .system_prompt_override
        .as_deref()
        .is_none_or(|prompt| prompt.trim().is_empty())
        && let Some(definition) = request
            .agent_definition
            .as_ref()
            .filter(|d| d.source == poem_agent::AgentDefinitionSource::BuiltIn)
        && let Some(role) =
            poem_agent::builtin_prompts::BuiltinSpecialist::from_agent_type(&definition.agent_type)
    {
        child.runtime_config.project.session.system_prompt =
            Some(crate::runtime::builtin_specialist_prompt(&child, role));
    }
    merge_agent_mcp_servers_into_child_context(&mut child, request);

    // Install the child capability policy before constructing its MCP
    // controller. The controller performs an initial synchronization during
    // construction; policy must already include the Agent's allowed servers.
    child.capability_policy = Some(capability_policy_for_agent_launch(
        context.capability_policy.as_ref(),
        request,
    ));
    child.agent_worker_name = Some(request.name.clone());
    // `child_mcp_runtime_controller` performs the initial MCP synchronization.
    // The child capability policy must therefore already be installed; doing
    // this afterwards makes every newly-added Agent MCP appear policy-blocked
    // during its first real connection attempt.
    child.mcp_runtime = child_mcp_runtime_controller(context, &child);
    restrict_specialist_to_mcp_tools(&mut child, request);
    child.mcp_instructions_state = Arc::new(Mutex::new(Default::default()));

    child
}

fn restrict_specialist_to_mcp_tools(child: &mut CliContext, request: &AgentLaunchRequest) {
    let Some(definition) = request.agent_definition.as_ref() else {
        return;
    };
    if definition.required_mcp_servers.is_empty() {
        return;
    }
    let required = definition
        .required_mcp_servers
        .iter()
        .map(|name| normalize_mcp_server_name(name))
        .collect::<std::collections::BTreeSet<_>>();
    // Dynamic MCP tools are discovered after the transport cache is populated.
    // Restrict by the required server prefix instead of snapshotting a possibly
    // empty tools/list result during child construction.
    let mut allowed = crate::runtime::effective_mcp_servers_for_runtime(child)
        .keys()
        .filter(|server| {
            let normalized = normalize_mcp_server_name(server);
            required.iter().any(|name| {
                normalized == *name || normalized.contains(name) || name.contains(&normalized)
            })
        })
        .map(|server| format!("mcp__{server}__*"))
        .collect::<Vec<_>>();
    // MCP tools may be deferred from the initial model request. The model
    // must retain ToolSearch to load those tools by reference; otherwise a
    // specialist can see the server lease but can never discover its tools.
    allowed.push("ToolSearch".to_string());
    let existing = child
        .capability_policy
        .as_ref()
        .and_then(|policy| policy.allowed_tools.clone())
        .filter(|names| !names.is_empty());
    let filtered = existing.map(|names| {
        names
            .into_iter()
            .filter(|name| {
                allowed.iter().any(|candidate| {
                    candidate.eq_ignore_ascii_case(name)
                        || candidate.strip_suffix('*').is_some_and(|prefix| {
                            !prefix.is_empty()
                                && name
                                    .to_ascii_lowercase()
                                    .starts_with(&prefix.to_ascii_lowercase())
                        })
                })
            })
            .collect()
    });
    if let Some(policy) = child.capability_policy.as_mut() {
        let mut final_allowed = filtered.unwrap_or(allowed);
        if !final_allowed
            .iter()
            .any(|name| name.eq_ignore_ascii_case("ToolSearch"))
        {
            final_allowed.push("ToolSearch".to_string());
        }
        policy.allowed_tools = Some(final_allowed);
        policy
            .disallowed_tools
            .retain(|name| !name.starts_with("mcp__"));
    }
}

fn child_mcp_runtime_controller(
    parent: &CliContext,
    child: &CliContext,
) -> Arc<Mutex<crate::mcp_runtime_controller::McpRuntimeController>> {
    let (parent_leases, parent_diagnostics) = match parent.mcp_runtime.lock() {
        Ok(controller) => (
            controller.active_provider_leases(),
            controller
                .diagnostics()
                .into_iter()
                .map(|diagnostic| (diagnostic.name.clone(), diagnostic))
                .collect::<std::collections::BTreeMap<_, _>>(),
        ),
        Err(_) => {
            tracing::warn!("{}", t("agent.parentMcpReadFailed"));
            (
                std::collections::BTreeMap::new(),
                std::collections::BTreeMap::new(),
            )
        }
    };
    let inherited = parent_leases
        .into_iter()
        .filter(|(server_name, _)| parent_mcp_server_is_inheritable(parent, child, server_name))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut controller = crate::mcp_runtime_controller::McpRuntimeController::new();
    controller.inherit_provider_leases(child, inherited, parent_diagnostics);
    // The child may introduce MCP servers that were not present in the parent
    // (for example an explicitly addressed bundled `@builtin-mcp-*` server).
    // Keep optional servers dormant. Required-server preflight activates only
    // the selected targets; the parent retains revocation over child-owned hosts.
    let controller = Arc::new(Mutex::new(controller));
    if let Ok(mut owner) = parent.mcp_runtime.lock() {
        owner.register_child_owner(&controller);
    }
    controller
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .sync(child);
    controller
}

fn parent_mcp_server_is_inheritable(
    parent: &CliContext,
    child: &CliContext,
    server_name: &str,
) -> bool {
    if !crate::runtime::mcp_server_allowed_by_context_policy(child, server_name) {
        return false;
    }
    let mut parent_servers = crate::runtime::effective_mcp_servers_for_runtime(parent);
    parent_servers
        .extend(crate::runtime::plugin_mcp_servers_for_runtime(parent).unwrap_or_default());
    let mut child_servers = crate::runtime::effective_mcp_servers_for_runtime(child);
    child_servers.extend(crate::runtime::plugin_mcp_servers_for_runtime(child).unwrap_or_default());
    let Some(parent_config) = parent_servers.get(server_name) else {
        return false;
    };
    let Some(child_config) = child_servers.get(server_name) else {
        return false;
    };
    if child_config.disabled {
        return false;
    }
    crate::mcp_runtime_controller::connection_transport_fingerprint(parent_config)
        == crate::mcp_runtime_controller::connection_transport_fingerprint(child_config)
}

#[cfg(test)]
fn validate_required_agent_mcp_servers(
    context: &CliContext,
    request: &AgentLaunchRequest,
) -> Result<(), CliError> {
    validate_required_agent_mcp_servers_with_control(context, request, &QueryControl::default())
}

fn validate_required_agent_mcp_servers_with_control(
    context: &CliContext,
    request: &AgentLaunchRequest,
    query_control: &QueryControl,
) -> Result<(), CliError> {
    let Some(definition) = request.agent_definition.as_ref() else {
        return Ok(());
    };
    if definition.required_mcp_servers.is_empty() {
        return Ok(());
    }

    let mut required = definition.required_mcp_servers.clone();
    required.sort_by_key(|name| name.to_ascii_lowercase());
    required.dedup_by(|left, right| left.eq_ignore_ascii_case(right));

    let allowed = context
        .capability_policy
        .as_ref()
        .and_then(|policy| policy.allowed_mcp_servers.as_ref());
    let mut failures = Vec::new();
    let mut required_candidates = Vec::new();
    for pattern in &required {
        let normalized_pattern = normalize_mcp_server_name(pattern);
        let mut effective_servers = crate::runtime::effective_mcp_servers_for_runtime(context);
        effective_servers.extend(crate::runtime::plugin_mcp_servers_for_runtime(context)?);
        let matching = effective_servers
            .iter()
            .filter(|(name, _)| {
                let normalized_name = normalize_mcp_server_name(name);
                normalized_name == normalized_pattern
                    || normalized_name.contains(&normalized_pattern)
                    || normalized_pattern.contains(&normalized_name)
            })
            .collect::<Vec<_>>();
        if matching.is_empty() {
            failures.push(format!("{pattern}: not configured"));
            continue;
        }
        let candidates = matching
            .into_iter()
            .filter_map(|(name, config)| {
                if config.disabled {
                    return None;
                }
                if allowed.is_some_and(|allowed| {
                    !allowed.iter().any(|candidate| {
                        normalize_mcp_server_name(candidate) == normalize_mcp_server_name(name)
                    })
                }) {
                    return None;
                }
                Some(name.clone())
            })
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            failures.push(format!(
                "{pattern}: all matching servers are disabled or blocked by Agent MCP capability policy"
            ));
        } else {
            required_candidates.push((pattern.clone(), candidates));
        }
    }
    if !failures.is_empty() {
        return Err(CliError::Config {
            reason: t_with_params(
                "cli.agentRuntime.requiredMcpPreflightFailed",
                &[
                    ("agentType", &definition.agent_type),
                    ("failures", &failures.join("; ")),
                ],
            ),
        });
    }

    let cancellation = poem_mcp::McpCancellationToken::new();
    if query_control.is_cancelled() {
        cancellation.cancel();
    }
    let startup_control = match query_control.timeout {
        Some(timeout) => poem_mcp::McpRequestControl::with_timeout(cancellation.clone(), timeout),
        None => poem_mcp::McpRequestControl::new(cancellation.clone()),
    };
    std::thread::scope(|scope| {
        let (done, receiver) = std::sync::mpsc::channel::<()>();
        scope.spawn(move || {
            while receiver.recv_timeout(std::time::Duration::from_millis(10))
                == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                if query_control.is_cancelled() {
                    cancellation.cancel();
                    break;
                }
            }
        });
        for (_, candidates) in &required_candidates {
            for name in candidates {
                let _ =
                    crate::mcp_runtime_controller::McpRuntimeController::connect_shared_provider(
                        &context.mcp_runtime,
                        context,
                        name,
                        &startup_control,
                    );
            }
        }
        drop(done);
    });
    let mut controller = context.mcp_runtime.lock().map_err(|_| CliError::Config {
        reason: t("cli.agentRuntime.mcpRuntimeLockPoisoned"),
    })?;
    let leases = controller.provider_leases(context);
    let diagnostics = controller
        .diagnostics()
        .into_iter()
        .map(|diagnostic| (diagnostic.name.clone(), diagnostic))
        .collect::<std::collections::BTreeMap<_, _>>();
    for (pattern, candidates) in required_candidates {
        let mut unhealthy = Vec::new();
        let mut connected = false;
        for name in &candidates {
            if let Some(provider) = leases.get(name) {
                connected = true;
                // KiCad's backend-state/health endpoints can relaunch the
                // desktop bridge while it is still initializing. Transport
                // discovery already happened in `sync`; defer the first real
                // tools/call to the model for KiCad, while retaining stale
                // lease detection for HTTP/other providers.
                if !normalize_mcp_server_name(name).contains("kicad") {
                    match provider.health_check() {
                        Ok(poem_mcp::registry::HealthStatus::Healthy) => {}
                        Ok(status) => unhealthy.push(format!("{name}={status:?}")),
                        Err(error) => unhealthy.push(format!("{name}={error}")),
                    }
                }
            }
        }
        if !unhealthy.is_empty() {
            // An inherited HTTP lease may have gone stale between turns.  Reconnect
            // only after an actual health failure; never probe/restart healthy
            // stdio desktop bridges during ordinary agent startup.
            for name in &candidates {
                let _ = controller.reconnect(context, name);
            }
            let refreshed = controller.provider_leases(context);
            unhealthy.clear();
            connected = false;
            for name in &candidates {
                if let Some(provider) = refreshed.get(name) {
                    connected = true;
                    if !normalize_mcp_server_name(name).contains("kicad") {
                        match provider.health_check() {
                            Ok(poem_mcp::registry::HealthStatus::Healthy) => {}
                            Ok(status) => unhealthy.push(format!("{name}={status:?}")),
                            Err(error) => unhealthy.push(format!("{name}={error}")),
                        }
                    }
                }
            }
        }
        if connected && unhealthy.is_empty() {
            continue;
        }
        let detail = candidates
            .iter()
            .map(|name| {
                diagnostics
                    .get(name)
                    .map(|diagnostic| {
                        format!(
                            "{name}={}",
                            diagnostic
                                .error
                                .clone()
                                .unwrap_or_else(|| diagnostic.state.clone())
                        )
                    })
                    .unwrap_or_else(|| format!("{name}=no connection diagnostic"))
            })
            .collect::<Vec<_>>()
            .join(", ");
        let detail = if unhealthy.is_empty() {
            detail
        } else {
            format!("{detail}; health={}", unhealthy.join(", "))
        };
        failures.push(format!("{pattern}: {detail}"));
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(CliError::Config {
            reason: t_with_params(
                "cli.agentRuntime.requiredMcpConnectionFailed",
                &[
                    ("agentType", &definition.agent_type),
                    ("failures", &failures.join("; ")),
                ],
            ),
        })
    }
}

/// Agent definitions historically used both `kicad` and
/// `builtin-mcp-kicad`. Keep one canonical name at every MCP boundary so the
/// required-server check, capability policy, and inherited leases agree.
fn normalize_mcp_server_name(value: &str) -> String {
    let mut name = value.trim().to_ascii_lowercase();
    if let Some(rest) = name.strip_prefix("builtin-mcp-") {
        name = rest.to_string();
    }
    name
}

fn merge_agent_mcp_servers_into_child_context(
    child: &mut CliContext,
    request: &AgentLaunchRequest,
) {
    let Some(definition) = request.agent_definition.as_ref() else {
        return;
    };
    let admin_trusted = matches!(
        definition.source,
        poem_agent::AgentDefinitionSource::BuiltIn
            | poem_agent::AgentDefinitionSource::Plugin
            | poem_agent::AgentDefinitionSource::PolicySettings
    );
    if crate::runtime::is_restricted_to_plugin_only_for_runtime(child, CustomizationSurface::Mcp)
        && !admin_trusted
    {
        tracing::warn!(
            agent = %definition.agent_type,
            source = definition.source.as_ts_source(),
            "{}",
            t("agent.pluginOnlyBlockedMcp")
        );
        return;
    }

    for spec in &definition.mcp_servers {
        if let Some(name) = spec.as_str() {
            if !child.runtime_config.project.mcp_servers.contains_key(name) {
                tracing::warn!(agent=%definition.agent_type, server=%name, "{}", t("cli.log.requiredMcpNotConfigured"));
            }
            continue;
        }
        let Some(object) = spec.as_object() else {
            tracing::warn!(
                agent = %definition.agent_type,
                "{}",
                t("agent.invalidMcpSpecMustBeStringOrObject")
            );
            continue;
        };
        if object.len() != 1 {
            tracing::warn!(
                agent = %definition.agent_type,
                "{}",
                t("agent.invalidMcpSpecSingleKeyRequired")
            );
            continue;
        }
        let Some((name, config_value)) = object.iter().next() else {
            tracing::warn!(
                agent = %definition.agent_type,
                "{}",
                t("agent.invalidMcpSpecSingleKeyRequired")
            );
            continue;
        };
        match serde_json::from_value::<poem_config::McpServerConfig>(config_value.clone()) {
            Ok(config) => {
                child
                    .runtime_config
                    .project
                    .mcp_servers
                    .insert(name.clone(), config);
            }
            Err(error) => tracing::warn!(
                agent = %definition.agent_type,
                server = %name,
                error = %error,
                "{}",
                t("agent.mcpConfigParseFailed")
            ),
        }
    }
}

fn capability_policy_for_agent_launch(
    parent: Option<&AgentCapabilityPolicy>,
    request: &AgentLaunchRequest,
) -> AgentCapabilityPolicy {
    let allowed_tools = intersect_optional_capability_names(
        parent.and_then(|policy| policy.allowed_tools.as_deref()),
        request.allowed_tools.as_deref(),
    );
    let mut disallowed_tools = parent
        .map(|policy| policy.disallowed_tools.clone())
        .unwrap_or_default();
    disallowed_tools.extend(request.disallowed_tools.clone().unwrap_or_default());
    disallowed_tools.sort_by_key(|name| name.to_ascii_lowercase());
    disallowed_tools.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
    AgentCapabilityPolicy {
        allowed_tools,
        disallowed_tools,
        allowed_skills: parent.and_then(|policy| policy.allowed_skills.clone()),
        allowed_mcp_servers: parent.and_then(|policy| policy.allowed_mcp_servers.clone()),
    }
}

fn intersect_optional_capability_names(
    parent: Option<&[String]>,
    requested: Option<&[String]>,
) -> Option<Vec<String>> {
    match (parent, requested) {
        (None, None) => None,
        (Some(parent), None) => Some(parent.to_vec()),
        (None, Some(requested)) => Some(requested.to_vec()),
        (Some(parent), Some(requested)) => {
            let requested = requested
                .iter()
                .map(|name| name.trim().to_ascii_lowercase())
                .collect::<std::collections::BTreeSet<_>>();
            Some(
                parent
                    .iter()
                    .filter(|name| requested.contains(&name.trim().to_ascii_lowercase()))
                    .cloned()
                    .collect(),
            )
        }
    }
}

fn restricted_child_permission_mode(parent: &str, requested: &str) -> String {
    let parent = parent.trim();
    let requested = requested.trim();
    let Some(parent_level) = permission_mode_level(parent) else {
        return "deny".to_string();
    };
    let Some(requested_level) = permission_mode_level(requested) else {
        return parent.to_string();
    };

    if requested_level <= parent_level {
        requested.to_string()
    } else {
        parent.to_string()
    }
}

fn permission_mode_level(mode: &str) -> Option<u8> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "deny" | "denyall" | "deny-all" | "dontask" | "plan" => Some(0),
        "ask" | "default" | "bubble" | "" => Some(1),
        // 自动接受编辑 / 自动模式严格高于 ask，子 agent 不能借此绕过父级的询问。
        "acceptedits" | "auto" => Some(2),
        "allow" | "allowall" | "allow-all" | "bypass" | "bypasspermissions" | "yolo" => Some(3),
        _ => None,
    }
}

/// Resolves an Agent `cwd` against the parent workspace root.
///
/// The result is accepted only when it lies inside the parent workspace. Outside
/// paths are rejected with an error and never rewritten. Containment is checked
/// on the lexically normalized path and on the canonical path of the deepest
/// existing ancestor, so `..` components and symlinks/junctions cannot escape.
/// Comparison is case-insensitive on Windows.
fn resolve_agent_launch_cwd(
    parent_workspace_root: &std::path::Path,
    cwd: Option<&str>,
) -> Result<PathBuf, ToolError> {
    let Some(cwd) = cwd.map(str::trim).filter(|value| !value.is_empty()) else {
        return Ok(parent_workspace_root.to_path_buf());
    };
    let path = PathBuf::from(cwd);
    let requested = if path.is_absolute() {
        poem_utils::path::normalize(&path)
    } else {
        poem_utils::path::normalize(&parent_workspace_root.join(path))
    };
    let parent = poem_utils::path::normalize(parent_workspace_root);
    let parent_canonical = canonicalize_existing_prefix(&parent);
    let requested_canonical = canonicalize_existing_prefix(&requested);
    let inside = path_is_within(&requested, &parent)
        && path_is_within(&requested_canonical, &parent_canonical);
    if inside {
        Ok(requested)
    } else {
        Err(ToolError::InvalidInput {
            reason: t_with_params(
                "cli.agentRuntime.cwdOutsideWorkspace",
                &[
                    ("cwd", &cwd.to_string()),
                    ("requested", &requested.display().to_string()),
                    ("allowed", &parent.display().to_string()),
                ],
            ),
        })
    }
}

/// Canonicalizes the longest existing ancestor of `path` and re-appends the rest.
/// This resolves symlinks and junctions for paths that exist and still yields a
/// usable comparison for nonexistent tails.
fn canonicalize_existing_prefix(path: &std::path::Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut tail = Vec::new();
    loop {
        if let Ok(canonical) = existing.canonicalize() {
            let canonical = strip_verbatim_prefix(&canonical);
            return tail
                .iter()
                .rev()
                .fold(canonical, |acc, part: &std::ffi::OsString| acc.join(part));
        }
        match existing.file_name() {
            Some(name) => {
                tail.push(name.to_os_string());
                existing.pop();
            }
            None => return path.to_path_buf(),
        }
    }
}

/// Converts Windows verbatim canonical paths (`\\?\D:\x`) to plain `D:\x` so that
/// canonical and non-canonical forms of the same location compare equal.
fn strip_verbatim_prefix(path: &std::path::Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// Component-wise containment. Case-insensitive on Windows, where the file
/// system is case-insensitive by default.
fn path_is_within(candidate: &std::path::Path, root: &std::path::Path) -> bool {
    fn fold(path: &std::path::Path) -> Vec<String> {
        path.components()
            .map(|component| {
                let text = component.as_os_str().to_string_lossy().to_string();
                if cfg!(windows) {
                    text.to_ascii_lowercase()
                } else {
                    text
                }
            })
            .collect()
    }
    let candidate = fold(candidate);
    let root = fold(root);
    candidate.len() >= root.len() && candidate[..root.len()] == root[..]
}

fn query_events_to_protocol_messages(events: &[QueryEvent]) -> (Vec<Message>, AgentUsage) {
    let mut messages = Vec::new();
    let mut usage = AgentUsage::default();
    for event in events {
        match event {
            QueryEvent::Message { message } => messages.push(message.clone()),
            QueryEvent::Usage {
                input_tokens,
                output_tokens,
            } => usage.record_request(*input_tokens, *output_tokens),
            _ => {}
        }
    }
    (messages, usage)
}

fn protocol_messages_to_finalize_json(
    messages: &[Message],
    usage_input: u64,
    usage_output: u64,
) -> Vec<serde_json::Value> {
    let usage_json = serde_json::json!({
        "input_tokens": usage_input,
        "output_tokens": usage_output,
        "cache_creation_input_tokens": serde_json::Value::Null,
        "cache_read_input_tokens": serde_json::Value::Null,
        "server_tool_use": serde_json::Value::Null,
        "service_tier": serde_json::Value::Null,
        "cache_creation": serde_json::Value::Null,
    });
    let mut out = Vec::new();
    let request_id = "subagent-req";
    let mut last_assistant_index = None;
    for (index, message) in messages.iter().enumerate() {
        if message.role == MessageRole::Assistant {
            last_assistant_index = Some(index);
        }
    }
    for (index, message) in messages.iter().enumerate() {
        match message.role {
            MessageRole::User => {
                out.push(serde_json::json!({
                    "type": "user",
                    "message": {
                        "content": content_blocks_to_json_array(&message.content),
                    }
                }));
            }
            MessageRole::Assistant => {
                let usage = if last_assistant_index == Some(index) {
                    usage_json.clone()
                } else {
                    empty_usage_json_for_finalize()
                };
                let content = content_blocks_to_json_array(&message.content);
                out.push(serde_json::json!({
                    "type": "assistant",
                    "requestId": request_id,
                    "message": {
                        "content": content,
                        "usage": usage,
                    }
                }));
            }
            MessageRole::System => {}
        }
    }
    out
}

fn empty_usage_json_for_finalize() -> serde_json::Value {
    serde_json::json!({
        "input_tokens": 0,
        "output_tokens": 0,
        "cache_creation_input_tokens": serde_json::Value::Null,
        "cache_read_input_tokens": serde_json::Value::Null,
        "server_tool_use": serde_json::Value::Null,
        "service_tier": serde_json::Value::Null,
        "cache_creation": serde_json::Value::Null,
    })
}

fn content_blocks_to_json_array(content: &[ContentBlock]) -> Vec<serde_json::Value> {
    content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(serde_json::json!({"type": "text", "text": text})),
            ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => {
                let input = serde_json::from_str::<serde_json::Value>(input_json)
                    .unwrap_or_else(|_| serde_json::json!({}));
                Some(serde_json::json!({
                    "type": "tool_use",
                    "id": id.as_str(),
                    "name": name,
                    "input": input,
                }))
            }
            ContentBlock::Thinking { thinking, state } => Some(serde_json::json!({
                "type": "thinking",
                "thinking": thinking,
                "provider_state": state,
            })),
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => Some(serde_json::json!({
                "type": "tool_result",
                "tool_use_id": tool_use_id.as_str(),
                "content": content,
                "is_error": is_error,
            })),
            ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error,
            } => Some(serde_json::json!({
                "type": "tool_result",
                "tool_use_id": tool_use_id.as_str(),
                "content": content,
                "is_error": is_error,
            })),
            _ => None,
        })
        .collect()
}

/// Reopen a Completed durable worker, run `queue` (the follow-up enqueue), and persist the task.
///
/// Only `Completed` may be reopened; any other lifecycle state is rejected by the control
/// plane and task manager with a clear error and is left untouched. If `queue` or the task
/// snapshot save fails, the in-memory task state is restored and the durable control plane
/// is compensated back to Completed. A follow-up already committed to the durable mailbox
/// before a snapshot failure remains queued and is delivered on the next reopen.
pub fn reopen_completed_agent_and_queue_in_session<E: std::fmt::Display>(
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
    queue: impl FnOnce() -> Result<(), E>,
) -> Result<(), String> {
    if !handles.is_current() {
        return Err(t("cli.agentRuntime.staleSessionGeneration"));
    }
    let task_id = TaskId::new(agent_id.as_str()).map_err(|e| e.to_string())?;
    let mut manager = handles.task_manager.lock().map_err(|e| e.to_string())?;
    let previous = manager.clone();
    manager
        .reopen_agent_for_lifecycle(&task_id)
        .map_err(|e| e.to_string())?;
    if let Err(error) = handles.control_plane.reopen(
        format!(
            "agent-reopen:{}:{}",
            agent_id.as_str(),
            uuid::Uuid::new_v4()
        ),
        agent_id,
    ) {
        manager.restore_memory(previous);
        return Err(error.to_string());
    }
    let compensate = |reason: &str| {
        let result = handles.control_plane.complete(
            format!(
                "agent-reopen-rollback:{}:{}",
                agent_id.as_str(),
                uuid::Uuid::new_v4()
            ),
            agent_id,
            None,
        );
        if let Err(rollback) = result {
            tracing::error!(
                agent_id = %agent_id.as_str(),
                error = %rollback,
                reason,
                "{}", t("cli.log.rollbackReopenFailed")
            );
        }
    };
    if let Err(error) = queue() {
        manager.restore_memory(previous);
        compensate("queue failed");
        return Err(error.to_string());
    }
    if let Err(error) = manager.save_snapshot(&handles.task_snapshot_path()) {
        manager.restore_memory(previous);
        compensate("task snapshot save failed");
        return Err(error.to_string());
    }
    Ok(())
}

/// Queue a follow-up while handling a possibly stale Completed snapshot.
/// Returns true only when this call reopened the worker and must schedule recovery.
pub fn queue_or_reopen_agent_followup_in_session(
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
    message_id: &str,
    message: &str,
) -> Result<bool, String> {
    if !handles.is_current() {
        return Err(t("cli.agentRuntime.staleSessionGeneration"));
    }
    match handles
        .control_plane
        .snapshot(agent_id)
        .map_err(|error| error.to_string())?
        .state
    {
        poem_agent::ControlAgentState::Completed => {
            reopen_completed_agent_and_queue_in_session(handles, agent_id, || {
                handles.control_plane.queue_pending(
                    format!("send-message-event:{message_id}"),
                    message_id.to_string(),
                    agent_id,
                    message.to_string(),
                )
            })?;
            Ok(true)
        }
        poem_agent::ControlAgentState::Running | poem_agent::ControlAgentState::Suspended => {
            handles
                .control_plane
                .queue_pending(
                    format!("send-message-event:{message_id}"),
                    message_id.to_string(),
                    agent_id,
                    message.to_string(),
                )
                .map_err(|error| error.to_string())?;
            Ok(false)
        }
        state => Err(format!(
            "Agent is {state:?} and cannot accept a follow-up message"
        )),
    }
}

/// Interrupt one recoverable background worker from an authenticated host UI.
pub fn interrupt_agent_in_session(
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
) -> Result<(), String> {
    interrupt_agent_in_session_with_event(
        handles,
        None,
        agent_id,
        &format!("host-interrupt:{}", uuid::Uuid::new_v4()),
        None,
    )
    .map_err(|error| error.to_string())
}

pub(crate) fn interrupt_agent_in_session_with_event(
    handles: &crate::session_agent_state::SessionAgentHandles,
    caller: Option<&AgentId>,
    agent_id: &AgentId,
    event_id: &str,
    tool_control: Option<&poem_tools::ToolExecutionControl>,
) -> Result<(), ToolError> {
    let invalid = |reason: String| ToolError::InvalidInput { reason };
    let _io = crate::session_agent_state::session_io_guard();
    if let Some(control) = tool_control {
        if control.is_timed_out() {
            return Err(ToolError::TimedOut {
                tool_name: "InterruptAgent".into(),
            });
        }
        if control.is_cancelled() {
            return Err(ToolError::Cancelled);
        }
    }
    if !handles.is_current() {
        return Err(invalid(t("cli.agentRuntime.staleSessionGeneration")));
    }
    let snapshot = handles
        .supervisor
        .snapshot()
        .map_err(|e| invalid(e.to_string()))?;
    if caller.is_some_and(|caller| {
        !snapshot
            .runs
            .iter()
            .any(|run| run.spec.id == *caller && !run.is_terminal())
    }) || !poem_agent::durable_control_plane::descendants_of(&snapshot, caller)
        .iter()
        .any(|item| item.id == *agent_id)
    {
        return Err(invalid(
            "worker target is outside the active caller's Agent subtree".into(),
        ));
    }
    let state = handles
        .control_plane
        .snapshot(agent_id)
        .map_err(|e| invalid(e.to_string()))?
        .state;
    if matches!(
        state,
        poem_agent::ControlAgentState::Running | poem_agent::ControlAgentState::Suspended
    ) {
        require_recoverable_background_task(handles, agent_id).map_err(invalid)?;
    }
    handles
        .control_plane
        .interrupt_worker(event_id, caller, agent_id)
        .map_err(|e| invalid(e.to_string()))?;
    // A replay of an earlier interrupt must never cancel a newly resumed query.
    if handles
        .control_plane
        .snapshot(agent_id)
        .map_err(|e| invalid(e.to_string()))?
        .state
        == poem_agent::ControlAgentState::Suspended
    {
        if let Some(token) = handles
            .active_agent_cancellations
            .lock()
            .map_err(|e| invalid(e.to_string()))?
            .get(agent_id)
        {
            token.cancel();
        }
    }
    Ok(())
}

/// Validate a user-selected model without changing provider or credentials.
pub fn validate_agent_model_override(model: &str) -> Result<String, String> {
    let model = model.trim();
    if model.is_empty() || model.len() > 256 || model.chars().any(char::is_control) {
        return Err("Agent model must be a nonempty model ID of at most 256 bytes without control characters".into());
    }
    Ok(model.to_string())
}

pub fn agent_model_override_in_session(
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
) -> Result<Option<String>, String> {
    Ok(agent_api_selection_in_session(handles, agent_id)?.model)
}

fn agent_api_selection_from_metadata(
    metadata: &std::collections::HashMap<String, serde_json::Value>,
) -> AgentApiSelection {
    AgentApiSelection {
        profile_id: metadata
            .get("agentApiProfileOverride")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        model: metadata
            .get("agentModelOverride")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
    }
}

pub fn agent_api_selection_in_session(
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
) -> Result<AgentApiSelection, String> {
    if !handles.is_current() {
        return Err("stale session generation".into());
    }
    let mut manager = handles.task_manager.lock().map_err(|e| e.to_string())?;
    manager
        .refresh_snapshot(&handles.task_snapshot_path())
        .map_err(|e| e.to_string())?;
    let task_id = TaskId::new(agent_id.as_str()).map_err(|e| e.to_string())?;
    let selection = manager
        .get(&task_id)
        .map(|task| agent_api_selection_from_metadata(&task.metadata))
        .unwrap_or_default();
    if let Some(model) = selection.model.as_deref() {
        validate_agent_model_override(model)?;
    }
    Ok(selection)
}

/// The caller serializes this with mailbox/lifecycle changes using session_io_guard.
pub fn set_agent_model_override_in_session(
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
    model: Option<&str>,
) -> Result<(), String> {
    let mut selection = agent_api_selection_in_session(handles, agent_id)?;
    selection.model = model.map(validate_agent_model_override).transpose()?;
    set_agent_api_selection_in_session(handles, agent_id, &selection)
}

/// Persist provider and model together before making a queued message visible.
/// Caller holds session_io_guard, including while rolling back a failed enqueue.
pub fn set_agent_api_selection_in_session(
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
    selection: &AgentApiSelection,
) -> Result<(), String> {
    if let Some(model) = selection.model.as_deref() {
        validate_agent_model_override(model)?;
    }
    if !handles.is_current() {
        return Err("stale session generation".into());
    }
    handles
        .control_plane
        .snapshot(agent_id)
        .map_err(|e| e.to_string())?;
    let mut manager = handles.task_manager.lock().map_err(|e| e.to_string())?;
    manager
        .refresh_snapshot(&handles.task_snapshot_path())
        .map_err(|e| e.to_string())?;
    let previous = manager.clone();
    let task_id = TaskId::new(agent_id.as_str()).map_err(|e| e.to_string())?;
    manager
        .set_metadata(
            &task_id,
            "agentModelOverride",
            serde_json::json!(selection.model),
        )
        .map_err(|e| e.to_string())?;
    manager
        .set_metadata(
            &task_id,
            "agentApiProfileOverride",
            serde_json::json!(selection.profile_id),
        )
        .map_err(|e| e.to_string())?;
    if let Err(error) = manager.save_snapshot(&handles.task_snapshot_path()) {
        manager.restore_memory(previous);
        return Err(error.to_string());
    }
    Ok(())
}

/// Explicitly resume one durable worker without scheduling unrelated agents.
pub fn resume_agent_in_session(
    context: Arc<CliContext>,
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
) -> Result<(), String> {
    let caller = context
        .agent_worker_name
        .as_deref()
        .map(AgentId::new)
        .transpose()
        .map_err(|e| e.to_string())?;
    resume_agent_in_session_with_event(
        context,
        handles,
        caller.as_ref(),
        agent_id,
        &format!("host-resume:{}", uuid::Uuid::new_v4()),
        None,
    )
    .map(|_| ())
}

pub(crate) fn require_recoverable_background_task(
    handles: &crate::session_agent_state::SessionAgentHandles,
    agent_id: &AgentId,
) -> Result<(), String> {
    let task_id = TaskId::new(agent_id.as_str()).map_err(|e| e.to_string())?;
    let manager = handles.task_manager.lock().map_err(|e| e.to_string())?;
    let task = manager
        .list_background_running()
        .into_iter()
        .find(|task| task.id == task_id)
        .ok_or_else(|| t("cli.agentRuntime.noRecoverableRunningTask"))?;
    let request: AgentLaunchRequest = serde_json::from_value(
        task.metadata
            .get("agentLaunchRequest")
            .cloned()
            .ok_or_else(|| t("agent.missingLaunchRequest"))?,
    )
    .map_err(|e| e.to_string())?;
    let typed_fork =
        request.is_fork && request.query_source.as_deref() == Some("agent:builtin:fork");
    if request.name != agent_id.as_str()
        || !request.run_in_background
        || (request.agent_definition.is_none() && !typed_fork)
    {
        return Err(
            "Agent launch metadata does not identify a recoverable background worker".into(),
        );
    }
    Ok(())
}

/// Returns whether recovery was requested. A replay of an earlier resume never
/// resumes a later pause; a Running replay may repair a commit/scheduling crash gap.
pub(crate) fn resume_agent_in_session_with_event(
    context: Arc<CliContext>,
    handles: &crate::session_agent_state::SessionAgentHandles,
    caller: Option<&AgentId>,
    agent_id: &AgentId,
    event_id: &str,
    tool_control: Option<&poem_tools::ToolExecutionControl>,
) -> Result<bool, String> {
    {
        let _io = crate::session_agent_state::session_io_guard();
        if tool_control.is_some_and(|control| control.is_cancelled() || control.is_timed_out()) {
            return Err("ResumeAgent was cancelled or timed out before transition".into());
        }
        if !handles.is_current() {
            return Err(t("cli.agentRuntime.staleSessionGeneration"));
        }
        let snapshot = handles.supervisor.snapshot().map_err(|e| e.to_string())?;
        if caller.is_some_and(|caller| {
            !snapshot
                .runs
                .iter()
                .any(|run| run.spec.id == *caller && !run.is_terminal())
        }) || !poem_agent::durable_control_plane::descendants_of(&snapshot, caller)
            .iter()
            .any(|item| item.id == *agent_id)
        {
            return Err("worker target is outside the active caller's Agent subtree".into());
        }
        require_recoverable_background_task(handles, agent_id)?;
        // A local worker may be queued for its lifecycle lock. Do not resume it
        // with an already-cancelled token, even if no worker owns the OS lock yet.
        if handles.has_live_agent(agent_id) {
            if handles
                .control_plane
                .snapshot(agent_id)
                .map_err(|e| e.to_string())?
                .state
                == poem_agent::ControlAgentState::Suspended
            {
                return Err(
                    "Agent worker is still stopping; retry ResumeAgent after it exits".into(),
                );
            }
            // Recheck ACL and idempotency even when a live Running worker exists.
            let commit = handles
                .control_plane
                .resume_worker(event_id, caller, agent_id)
                .map_err(|e| e.to_string())?;
            if commit.duplicate
                && handles
                    .control_plane
                    .snapshot(agent_id)
                    .map_err(|e| e.to_string())?
                    .state
                    != poem_agent::ControlAgentState::Running
            {
                return Ok(false);
            }
            return Ok(true);
        }
        let running = handles.supervisor.try_with_agent_worker_lock(agent_id, || {
            handles.control_plane.resume_worker(event_id, caller, agent_id).map_err(|e| e.to_string())?;
            Ok::<_, String>(handles.control_plane.snapshot(agent_id).map_err(|e| e.to_string())?.state == poem_agent::ControlAgentState::Running)
        }).map_err(|e| e.to_string())?.ok_or_else(|| "Agent worker is still stopping in another process; retry ResumeAgent after it exits".to_string())??;
        if !running {
            return Ok(false);
        }
    }
    let runtime = CliAgentRuntime::new_with_control_plane_and_cancellations(
        scoped_agent_context(context, handles),
        handles.task_manager.clone(),
        handles.control_plane.clone(),
        Some(handles.output_store.clone()),
        handles.task_snapshot_path(),
        Arc::new(SubagentQueryExecutor::from_cli_core()),
        handles.recovery_started.clone(),
        handles.active_agent_cancellations(),
    );
    runtime.recover_background_workers_for(Some(agent_id));
    if handles.has_live_agent(agent_id) {
        return Ok(true);
    }
    let task_id = TaskId::new(agent_id.as_str()).map_err(|e| e.to_string())?;
    let manager = handles.task_manager.lock().map_err(|e| e.to_string())?;
    if manager
        .get(&task_id)
        .is_some_and(|task| task.status == poem_task::TaskStatus::Finished)
    {
        return Ok(true);
    }
    Err(t("cli.agentRuntime.agentNotResumed"))
}

/// `ListAgents` 工具的运行时：**构造时绑定到唯一的调用者**，只列出该调用者的后代。
///
/// 调用者身份取自 `CliContext::agent_worker_name`：主会话为 `None`（列出本会话全部 agent），
/// 子 agent 为它自己的名字（只列出它自己创建的后代）。这与权限路径使用的是同一个身份来源，
/// 没有另起一套。控制平面本身按会话隔离（每个会话一个 `SessionAgentHandles`），
/// 所以不同父会话之间天然互不可见。
pub struct CliListAgentsRuntime {
    control_plane: Arc<DurableAgentControlPlane>,
    caller: Option<AgentId>,
}

impl CliListAgentsRuntime {
    /// 绑定到 `context` 所代表的调用者。`agent_worker_name` 存在但不是合法 agent id 时返回 `None`，
    /// 调用方应当**不注册**该工具：宁可让这个子 agent 没有 `ListAgents`，也不能退化成"当作主会话"
    /// 而看到整棵树。
    pub fn for_context(
        context: &CliContext,
        control_plane: Arc<DurableAgentControlPlane>,
    ) -> Option<Self> {
        let caller = match context.agent_worker_name.as_deref() {
            None => None,
            Some(name) => Some(AgentId::new(name.to_string()).ok()?),
        };
        Some(Self {
            control_plane,
            caller,
        })
    }
}

/// `ListAgents` 对外暴露的状态词汇。
///
/// 显式映射，**不使用 `Debug` 或 serde 的输出**：模型会把这些字符串当接口用，
/// 内部枚举改名不能悄悄改变工具输出。词汇刻意只覆盖控制平面真实能产生的状态，
/// 不照搬 GUI 的状态（GUI 的 `interrupted` 等是 `agent_bridge` 另一层投影出来的，
/// 控制平面里没有对应值，照搬会声称一个产生不了的状态）。
///
/// - `waiting`：Agent 暂停且尚未结束；消息仍可排队，显式 ResumeAgent 恢复 worker。
/// - 终态：`completed`、`failed`、`cancelled`、`closed`，不会再接收消息。
pub(crate) fn list_agents_state_label(state: poem_agent::ControlAgentState) -> &'static str {
    use poem_agent::ControlAgentState as S;
    match state {
        S::Registered => "registered",
        S::Running => "running",
        S::Suspended => "waiting",
        S::Completed => "completed",
        S::Failed => "failed",
        S::Cancelled => "cancelled",
        S::Closed => "closed",
    }
}

impl poem_tools::additional_tools::ListAgentsRuntime for CliListAgentsRuntime {
    fn list_descendants(
        &self,
    ) -> Result<Vec<poem_tools::additional_tools::ListedAgent>, ToolError> {
        let items = self
            .control_plane
            .list_descendants(self.caller.as_ref())
            .map_err(|error| ToolError::InvalidInput {
                reason: t_with_params(
                    "agent.supervisorStateReadFailed",
                    &[("error", &error.to_string())],
                ),
            })?;
        Ok(items
            .into_iter()
            .map(|item| poem_tools::additional_tools::ListedAgent {
                id: item.id.as_str().to_string(),
                parent: item.parent.map(|parent| parent.as_str().to_string()),
                role: item.role,
                depth: item.depth,
                state: list_agents_state_label(item.state).to_string(),
                background: item.background,
                tokens_used: item.tokens_used,
                cost_usd: item.cost_usd,
            })
            .collect())
    }
}

/// Local messages target descendants or the immediate parent; main reports use
/// a separate durable inbox and never broaden inspection/control permissions.
/// 主会话仍可向当前会话中的任意 Agent 投递。
pub struct CliSendMessageAgentRuntime {
    control_plane: Arc<DurableAgentControlPlane>,
    caller: Result<Option<AgentId>, ()>,
    completed_agent_resumer:
        Option<Arc<dyn Fn(&AgentId, &str, &str) -> Result<(), String> + Send + Sync>>,
}

impl CliSendMessageAgentRuntime {
    fn resolve_message_target(
        &self,
        request: &SendMessageAgentRequest,
    ) -> Result<(SendMessageAgentRequest, bool), ToolError> {
        let caller = self.caller.as_ref().map_err(|_| ToolError::InvalidInput {
            reason: "message sender identity is invalid for this agent session".into(),
        })?;
        let Some(caller) = caller else {
            return Ok((request.clone(), false));
        };
        let snapshot = self
            .control_plane
            .supervisor()
            .snapshot()
            .map_err(|error| ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        let run = snapshot
            .runs
            .iter()
            .find(|run| run.spec.id == *caller && !run.is_terminal())
            .ok_or_else(|| ToolError::InvalidInput {
                reason: "only an active caller Agent may send messages".into(),
            })?;
        let mut resolved = request.clone();
        if request.to == "parent" {
            resolved.to = run
                .control_parent
                .as_ref()
                .map_or("main", AgentId::as_str)
                .to_string();
        }
        if resolved.to == "main" && run.control_parent.is_none() {
            return Ok((resolved, true));
        }
        if run
            .control_parent
            .as_ref()
            .is_some_and(|parent| parent.as_str() == resolved.to)
            || poem_agent::durable_control_plane::descendants_of(&snapshot, Some(caller))
                .iter()
                .any(|agent| agent.id.as_str() == resolved.to)
        {
            return Ok((resolved, false));
        }
        Err(ToolError::InvalidInput {reason:"message target is outside the caller's agent subtree and is not its immediate parent".into()})
    }

    pub fn for_context(context: &CliContext, control_plane: Arc<DurableAgentControlPlane>) -> Self {
        let caller = match context.agent_worker_name.as_deref() {
            None => Ok(None),
            Some(name) => AgentId::new(name.to_string()).map(Some).map_err(|_| ()),
        };
        Self {
            control_plane,
            caller,
            completed_agent_resumer: None,
        }
    }

    /// Enable the production follow-up path for a previously completed local Agent.
    /// The callback must durably reopen and queue before it schedules the worker.
    pub fn with_completed_agent_resumer(
        mut self,
        resumer: Arc<dyn Fn(&AgentId, &str, &str) -> Result<(), String> + Send + Sync>,
    ) -> Self {
        self.completed_agent_resumer = Some(resumer);
        self
    }
}

impl SendMessageAgentRuntime for CliSendMessageAgentRuntime {
    fn deliver_to_agent(
        &self,
        request: &SendMessageAgentRequest,
    ) -> Result<SendMessageAgentRuntimeResult, ToolError> {
        let (resolved, to_main) = self.resolve_message_target(request)?;
        if to_main {
            self.control_plane
                .report_to_main(
                    self.caller
                        .as_ref()
                        .ok()
                        .and_then(Option::as_ref)
                        .expect("authorized caller"),
                    &uuid::Uuid::new_v4().to_string(),
                    &resolved.message,
                )
                .map_err(|error| ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
            return Ok(SendMessageAgentRuntimeResult::ReportedToMain);
        }
        let request = &resolved;
        OrchestratorSendMessageAgentRuntime::with_control_plane(self.control_plane.clone())
            .deliver_to_agent(request)
    }

    fn deliver_to_agent_with_invocation_id(
        &self,
        request: &SendMessageAgentRequest,
        invocation_id: &str,
    ) -> Result<SendMessageAgentInvocationResult, ToolError> {
        let (resolved, to_main) = self.resolve_message_target(request)?;
        if to_main {
            let message_id = self
                .control_plane
                .report_to_main(
                    self.caller
                        .as_ref()
                        .ok()
                        .and_then(Option::as_ref)
                        .expect("authorized caller"),
                    invocation_id,
                    &resolved.message,
                )
                .map_err(|error| ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
            return Ok(SendMessageAgentInvocationResult {
                outcome: SendMessageAgentRuntimeResult::ReportedToMain,
                message_id: Some(message_id),
            });
        }
        let request = &resolved;
        let caller = self.caller.as_ref().map_err(|_| ToolError::InvalidInput {
            reason: "message sender identity is invalid for this agent session".to_string(),
        })?;
        let target = AgentId::new(request.to.clone()).map_err(|error| ToolError::InvalidInput {
            reason: t_with_params("agent.invalidId", &[("error", &error.to_string())]),
        })?;
        // Tool ids are unique only within their sender's conversation. Scope the key
        // to the caller so two agent branches cannot suppress each other's messages.
        let scoped_invocation_id = compatible_send_message_invocation_id(
            &self.control_plane,
            caller.as_ref(),
            invocation_id,
            &target,
            &request.message,
        )?;
        if self.completed_agent_resumer.is_some()
            && self
                .control_plane
                .snapshot(&target)
                .is_ok_and(|snapshot| snapshot.state == poem_agent::ControlAgentState::Completed)
        {
            let message_id =
                local_send_message_id(&scoped_invocation_id, &target, &request.message);
            if self
                .control_plane
                .pending_message_status(&target, &message_id)
                .map_err(|error| ToolError::InvalidInput {
                    reason: t_with_params(
                        "agent.supervisorStateReadFailed",
                        &[("error", &error.to_string())],
                    ),
                })?
                .is_some_and(|receipt| receipt.acked_at_ms.is_some())
            {
                return Ok(SendMessageAgentInvocationResult {
                    outcome: SendMessageAgentRuntimeResult::Queued,
                    message_id: Some(message_id),
                });
            }
            self.completed_agent_resumer
                .as_ref()
                .expect("checked above")(&target, &message_id, &request.message)
            .map_err(|reason| ToolError::InvalidInput { reason })?;
            return Ok(SendMessageAgentInvocationResult {
                outcome: SendMessageAgentRuntimeResult::Queued,
                message_id: Some(message_id),
            });
        }

        OrchestratorSendMessageAgentRuntime::with_control_plane(self.control_plane.clone())
            .deliver_to_agent_with_invocation_id(request, &scoped_invocation_id)
    }
}

fn scoped_send_message_invocation_id(caller: Option<&AgentId>, invocation_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"poem.send-message.sender.v2\0");
    digest.update([u8::from(caller.is_some())]);
    for part in [caller.map_or("", AgentId::as_str), invocation_id] {
        digest.update((part.len() as u64).to_le_bytes());
        digest.update(part.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

fn legacy_send_message_invocation_id(caller: Option<&AgentId>, invocation_id: &str) -> String {
    use sha2::{Digest, Sha256};
    let sender = caller.map_or("main", AgentId::as_str);
    let mut digest = Sha256::new();
    digest.update(b"poem.send-message.sender.v1\0");
    digest.update(sender.as_bytes());
    digest.update(b"\0");
    digest.update(invocation_id.as_bytes());
    format!("{:x}", digest.finalize())
}

/// Preserve a provable V1 acceptance without attributing an ambiguous sender's
/// receipt to another caller. New invocations always use framed V2 identities.
fn compatible_send_message_invocation_id(
    control_plane: &DurableAgentControlPlane,
    caller: Option<&AgentId>,
    invocation_id: &str,
    target: &AgentId,
    message: &str,
) -> Result<String, ToolError> {
    let current = scoped_send_message_invocation_id(caller, invocation_id);
    let legacy = legacy_send_message_invocation_id(caller, invocation_id);
    let legacy_message_id = local_send_message_id(&legacy, target, message);
    let accepted = control_plane
        .supervisor()
        .committed_event_state(&format!("send-message-event:{legacy_message_id}"))
        .map_err(|error| ToolError::InvalidInput {
            reason: error.to_string(),
        })?;
    let Some((kind, snapshot)) = accepted else {
        return Ok(current);
    };
    let invalid = |reason: &str| ToolError::InvalidInput {
        reason: reason.into(),
    };
    // V1 encoded None as the literal name "main" and used NUL separators.
    // It did not persist the sender, so those historical collisions cannot be
    // assigned safely. Refuse rather than invent a receipt or enqueue a copy.
    if caller.is_some_and(|id| id.as_str() == "main" || id.as_str().contains('\0'))
        || snapshot.runs.iter().any(|run| {
            run.spec.id.as_str().contains('\0')
                || (caller.is_none() && run.spec.id.as_str() == "main")
        })
    {
        return Err(invalid(
            "Legacy message sender identity is ambiguous; use a new tool call ID",
        ));
    }
    if kind != "agent_control_pending"
        || !snapshot.runs.iter().any(|run| {
            run.spec.id == *target
                && run.control_message_ids.contains(&legacy_message_id)
                && run.pending_message_history.iter().any(|record| {
                    record.message_id == legacy_message_id && record.content == message
                })
        })
    {
        return Err(invalid(
            "Legacy message lacks its original durable acceptance",
        ));
    }
    Ok(legacy)
}

fn local_send_message_id(invocation_id: &str, target: &AgentId, message: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"poem.send-message.local.v1\0");
    digest.update(invocation_id.as_bytes());
    digest.update(b"\0");
    digest.update(target.as_str().as_bytes());
    digest.update(b"\0");
    digest.update(message.as_bytes());
    format!("send-message:{}:{:x}", target.as_str(), digest.finalize())
}

#[cfg(test)]
#[path = "agent_send_identity_tests.rs"]
mod send_identity_tests;

/// Dynamic task-record visibility shared by TaskList/Get/Update/Output/Stop.
/// A child may inspect and operate on its own Agent task and descendants; sibling
/// and ancestor Agent task records stay private. The main session remains unfiltered.
pub struct CliAgentTaskVisibility {
    control_plane: Arc<DurableAgentControlPlane>,
    caller: Result<Option<AgentId>, ()>,
}

impl std::fmt::Debug for CliAgentTaskVisibility {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("CliAgentTaskVisibility")
            .field("caller", &self.caller.as_ref().ok())
            .finish_non_exhaustive()
    }
}

impl CliAgentTaskVisibility {
    pub fn for_context(context: &CliContext, control_plane: Arc<DurableAgentControlPlane>) -> Self {
        let caller = match context.agent_worker_name.as_deref() {
            None => Ok(None),
            Some(name) => AgentId::new(name.to_string()).map(Some).map_err(|_| ()),
        };
        Self {
            control_plane,
            caller,
        }
    }
}

impl poem_tools::additional_tools::AgentTaskVisibility for CliAgentTaskVisibility {
    fn can_access_agent_task(&self, task_id: &str) -> bool {
        let Ok(Some(caller)) = &self.caller else {
            // Main session sees the whole task manager. Invalid child identity fails closed.
            return self.caller.is_ok();
        };
        let Ok(target) = AgentId::new(task_id.to_string()) else {
            return false;
        };
        if &target == caller {
            return true;
        }
        self.control_plane
            .list_descendants(Some(caller))
            .is_ok_and(|descendants| descendants.iter().any(|agent| agent.id == target))
    }
}

/// 共享 task 状态构建 `CliAgentRuntime`（TUI 与 workspace tool registry 共用）。
pub fn shared_cli_agent_runtime(
    context: Arc<CliContext>,
    handles: &crate::session_agent_state::SessionAgentHandles,
) -> Arc<CliAgentRuntime> {
    let context = scoped_agent_context(context, handles);
    let runtime = Arc::new(CliAgentRuntime::new_with_control_plane_and_cancellations(
        context,
        handles.task_manager.clone(),
        handles.control_plane.clone(),
        Some(handles.output_store.clone()),
        handles.task_snapshot_path(),
        Arc::new(SubagentQueryExecutor::from_cli_core()),
        handles.recovery_started.clone(),
        handles.active_agent_cancellations(),
    ));
    runtime.recover_background_workers();
    runtime
}

pub fn shared_cli_agent_runtime_with_event_callback(
    context: Arc<CliContext>,
    handles: &crate::session_agent_state::SessionAgentHandles,
    callback: Arc<dyn Fn(&QueryEvent) + Send + Sync>,
) -> Arc<CliAgentRuntime> {
    let context = scoped_agent_context(context, handles);
    let runtime = Arc::new(CliAgentRuntime::new_with_control_plane_and_cancellations(
        context,
        handles.task_manager.clone(),
        handles.control_plane.clone(),
        Some(handles.output_store.clone()),
        handles.task_snapshot_path(),
        Arc::new(SubagentQueryExecutor::from_cli_core_with_callback(Some(
            callback,
        ))),
        handles.recovery_started.clone(),
        handles.active_agent_cancellations(),
    ));
    runtime.recover_background_workers();
    runtime
}

pub fn shared_cli_agent_runtime_with_agent_event_callback(
    context: Arc<CliContext>,
    handles: &crate::session_agent_state::SessionAgentHandles,
    callback: Arc<dyn Fn(&str, &QueryEvent) + Send + Sync>,
) -> Arc<CliAgentRuntime> {
    let mut child_context = (*scoped_agent_context(context, handles)).clone();
    child_context.agent_event_callback = Some(callback.clone());
    let context = Arc::new(child_context);
    let runtime = Arc::new(CliAgentRuntime::new_with_control_plane_and_cancellations(
        context,
        handles.task_manager.clone(),
        handles.control_plane.clone(),
        Some(handles.output_store.clone()),
        handles.task_snapshot_path(),
        Arc::new(SubagentQueryExecutor::from_cli_core_with_agent_callback(
            None,
            Some(callback),
        )),
        handles.recovery_started.clone(),
        handles.active_agent_cancellations(),
    ));
    runtime.recover_background_workers();
    runtime
}

/// 使用当前 CLI 会话的真实 Agent runtime 构造 Coordinator 兼容控制面。
pub fn shared_cli_coordinator(
    context: Arc<CliContext>,
    handles: &crate::session_agent_state::SessionAgentHandles,
    config: poem_agent::CoordinatorConfig,
) -> poem_agent::Coordinator {
    let runtime = shared_cli_agent_runtime(context, handles);
    poem_agent::Coordinator::with_runtime(config, runtime)
}

/// Launch a configured foreground agent without an intermediate model turn.
///
/// Built-in commands such as `/statusline` already know the exact agent type
/// they need. Routing those commands through a parent `Agent` tool call both
/// wastes a model round and can incorrectly intersect the child's tool set
/// with a parent command-only allowlist. This path still applies the original
/// session capability and permission policies inside `context_for_agent_launch`.
pub fn launch_configured_foreground_agent(
    context: &CliContext,
    agent_type: &str,
    description: &str,
    prompt: &str,
) -> Result<String, CliError> {
    let definition = crate::runtime::load_agent_definitions_for_runtime(context)
        .into_iter()
        .find(|definition| definition.agent_type.eq_ignore_ascii_case(agent_type))
        .ok_or_else(|| CliError::Config {
            reason: t_with_params(
                "cli.agentRuntime.agentDefinitionNotFound",
                &[("agent_type", &agent_type.to_string())],
            ),
        })?;
    let session_id = crate::runtime::default_cli_session_id();
    let tasks_root =
        poem_config::cache_migration::workspace_state_directory(&context.workspace_root)
            .join("sessions")
            .join(session_id.as_str())
            .join("tasks");
    let handles = context
        .session_agent_state
        .handles_for_session(&session_id, tasks_root)
        .map_err(|reason| CliError::Config {
            reason: t_with_params(
                "cli.agentRuntime.restoreSessionAgentStateFailed",
                &[("reason", &reason.to_string())],
            ),
        })?;
    let runtime = shared_cli_agent_runtime(Arc::new(context.clone()), &handles);
    let request = AgentLaunchRequest {
        name: format!("{}-{}", definition.agent_type, uuid::Uuid::new_v4()),
        agent_type: definition.agent_type.clone(),
        agent_definition: Some(definition.clone()),
        description: description.to_string(),
        prompt: prompt.to_string(),
        run_in_background: false,
        // 子 Agent 从同一个 CliContext 解析主 Agent 的模型与 API 配置。
        model: None,
        allowed_tools: definition.tools.clone(),
        disallowed_tools: definition.disallowed_tools.clone(),
        team_name: None,
        mode: definition.permission_mode.clone(),
        isolation: definition.isolation.clone(),
        cwd: Some(context.workspace_root.display().to_string()),
        is_fork: false,
        query_source: None,
        use_exact_tools: false,
        inherits_model: false,
        api_profile: None,
        fork_context_messages: Vec::new(),
        fork_prompt_messages: Vec::new(),
        fork_system_prompt_override: None,
        fork_exact_tool_names: Vec::new(),
        fork_parent_is_non_interactive_session: None,
        effort: None,
        fork_parent_thinking_config: None,
    };
    let output = runtime
        .launch_agent(&request)
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })?;
    let text = output
        .output
        .get("content")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|block| block.get("text").and_then(serde_json::Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    if text.trim().is_empty() {
        Ok(output.output.to_string())
    } else {
        Ok(text)
    }
}

/// 使用 propagation 在异步作用域内自动传播 TraceContext。
///
/// 在请求处理入口调用此函数，确保 Trace ID 在整个请求链路中传播。
pub async fn with_trace_context<F, R>(f: F) -> R
where
    F: std::future::Future<Output = R>,
{
    let ctx = propagation::current_or_new();
    propagation::async_scope(&ctx, f).await
}

/// 获取当前 Trace ID（用于日志记录）。
pub fn current_trace_id() -> String {
    propagation::current()
        .map(|ctx| ctx.trace_id.clone())
        .unwrap_or_default()
}

/// 在同步作用域内设置 Trace ID（用于跨线程传播）。
pub fn with_trace_id<T, F>(trace_id: &str, f: F) -> T
where
    F: FnOnce() -> T,
{
    let ctx = poem_telemetry::TraceContext::from_traceparent(&format!(
        "00-{}-0000000000000000-01",
        trace_id
    ))
    .unwrap_or_else(poem_telemetry::TraceContext::new);
    propagation::scope(&ctx, f)
}

#[cfg(test)]
mod list_agents_isolation_tests {
    use super::{
        CliAgentTaskVisibility, CliListAgentsRuntime, CliSendMessageAgentRuntime,
        arm_agent_wall_time_deadline_with_token, authorize_agent_stop_scope,
        cancel_agent_subtree_workers,
    };
    use crate::command::CliContext;
    use poem_agent::{
        AgentBudget, AgentId, AgentSpec, DurableAgentControlPlane, DurableAgentSupervisor,
    };
    use poem_protocol::SessionId;
    use poem_tools::additional_tools::{
        ListAgentsRuntime, SendMessageAgentRequest, SendMessageAgentRuntime,
        SendMessageAgentRuntimeResult,
    };

    fn spec(id: &str) -> AgentSpec {
        AgentSpec {
            id: AgentId::new(id).unwrap(),
            role: "worker".to_string(),
            prompt: "SECRET-PROMPT".to_string(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        }
    }

    #[test]
    fn task_stop_retry_signals_descendant_tokens_after_durable_commit_replay() {
        let root =
            std::env::temp_dir().join(format!("poem-agent-stop-replay-{}", uuid::Uuid::new_v4()));
        let supervisor = std::sync::Arc::new(
            DurableAgentSupervisor::open(root.join("agent-supervisor.jsonl")).unwrap(),
        );
        let plane = DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 4).unwrap();
        let parent = AgentId::new("stop-parent").unwrap();
        let child = AgentId::new("stop-child").unwrap();
        plane
            .launch("launch-stop-parent", None, spec(parent.as_str()))
            .unwrap();
        plane
            .launch("launch-stop-child", Some(&parent), spec(child.as_str()))
            .unwrap();

        // Simulate a crash after durable commit but before in-memory cancellation tokens fired.
        plane
            .cancel_subtree("agent-stop:stop-parent", &parent)
            .unwrap();
        let parent_token = poem_core::CancellationToken::new();
        let child_token = poem_core::CancellationToken::new();
        let active =
            std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::from([
                (parent.clone(), parent_token.clone()),
                (child.clone(), child_token.clone()),
            ])));
        cancel_agent_subtree_workers(
            &plane,
            &active,
            &parent,
            &parent_token,
            "agent-stop:stop-parent".to_string(),
        )
        .unwrap();

        assert!(parent_token.is_cancelled());
        assert!(
            child_token.is_cancelled(),
            "replayed stop must signal descendants when durable state is already terminal"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn durable_stop_from_an_independent_supervisor_cancels_the_live_query() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-cross-supervisor-stop-{}",
            uuid::Uuid::new_v4()
        ));
        let journal = root.join("agent-supervisor.jsonl");
        let worker_supervisor =
            std::sync::Arc::new(DurableAgentSupervisor::open(&journal).unwrap());
        let worker_plane = std::sync::Arc::new(
            DurableAgentControlPlane::new(worker_supervisor, AgentBudget::default(), 4).unwrap(),
        );
        let stopper_supervisor =
            std::sync::Arc::new(DurableAgentSupervisor::open(&journal).unwrap());
        let stopper_plane =
            DurableAgentControlPlane::new(stopper_supervisor, AgentBudget::default(), 4).unwrap();
        let agent_id = AgentId::new("cross-supervisor-agent").unwrap();
        worker_plane
            .launch(
                "launch-cross-supervisor-agent",
                None,
                spec(agent_id.as_str()),
            )
            .unwrap();
        let (query, deadline_guard) = arm_agent_wall_time_deadline_with_token(
            worker_plane,
            agent_id.clone(),
            poem_core::CancellationToken::new(),
        );

        stopper_plane
            .cancel_subtree("external-task-stop", &agent_id)
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !query.cancellation_token.is_cancelled() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            query.cancellation_token.is_cancelled(),
            "worker watcher must observe the durable stop from another supervisor instance"
        );
        drop(deadline_guard);
        let _ = std::fs::remove_dir_all(root);
    }

    fn handles(
        root: &std::path::Path,
        session: &str,
    ) -> crate::session_agent_state::SessionAgentHandles {
        crate::session_agent_state::SessionAgentHandles::new(
            &SessionId::new(session).unwrap(),
            root.join(session).join("tasks"),
        )
        .unwrap()
    }

    fn ids(items: &[poem_tools::additional_tools::ListedAgent]) -> Vec<String> {
        items.iter().map(|item| item.id.clone()).collect()
    }

    /// 验收标准 1：不同父会话互不可见。
    /// 两个会话各有一个同名的根 agent 和子 agent；任何一方都只能看到自己会话里的。
    #[test]
    fn different_parent_sessions_never_see_each_others_agents() {
        let root =
            std::env::temp_dir().join(format!("poem-list-agents-iso-{}", uuid::Uuid::new_v4()));
        let one = handles(&root, "parent-one");
        let two = handles(&root, "parent-two");
        for (handles, child) in [(&one, "only-in-one"), (&two, "only-in-two")] {
            let root_id = AgentId::new("lead").unwrap();
            handles
                .control_plane
                .launch("l-lead", None, spec("lead"))
                .unwrap();
            handles
                .control_plane
                .launch(&format!("l-{child}"), Some(&root_id), spec(child))
                .unwrap();
        }
        let ctx = CliContext::snapshot(); // 主会话调用者：agent_worker_name = None
        assert!(ctx.agent_worker_name.is_none());

        let seen_one = CliListAgentsRuntime::for_context(&ctx, one.control_plane.clone())
            .unwrap()
            .list_descendants()
            .unwrap();
        let seen_two = CliListAgentsRuntime::for_context(&ctx, two.control_plane.clone())
            .unwrap()
            .list_descendants()
            .unwrap();

        assert!(ids(&seen_one).contains(&"only-in-one".to_string()));
        assert!(
            !ids(&seen_one).contains(&"only-in-two".to_string()),
            "{:?}",
            ids(&seen_one)
        );
        assert!(ids(&seen_two).contains(&"only-in-two".to_string()));
        assert!(
            !ids(&seen_two).contains(&"only-in-one".to_string()),
            "{:?}",
            ids(&seen_two)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// 同一会话内：子 agent 只能看到自己的后代，看不到兄弟、祖先或主会话里的其他 agent。
    #[test]
    fn a_child_sees_only_its_own_descendants_not_siblings_or_ancestors() {
        let root =
            std::env::temp_dir().join(format!("poem-list-agents-tree-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "parent-tree");
        let plane = &h.control_plane;
        let id = |n: &str| AgentId::new(n).unwrap();
        plane.launch("l-lead", None, spec("lead")).unwrap();
        plane.launch("l-a", Some(&id("lead")), spec("a")).unwrap();
        plane.launch("l-b", Some(&id("lead")), spec("b")).unwrap();
        plane.launch("l-a1", Some(&id("a")), spec("a1")).unwrap();
        plane.launch("l-b1", Some(&id("b")), spec("b1")).unwrap();

        let mut as_a = CliContext::snapshot();
        as_a.agent_worker_name = Some("a".to_string());
        let seen = CliListAgentsRuntime::for_context(&as_a, plane.clone())
            .unwrap()
            .list_descendants()
            .unwrap();
        assert_eq!(
            ids(&seen),
            vec!["a1".to_string()],
            "child a sees only its own child"
        );
        for forbidden in ["lead", "b", "b1", "a"] {
            assert!(
                !ids(&seen).contains(&forbidden.to_string()),
                "leaked {forbidden}"
            );
        }

        // 主会话看到全部。
        let main = CliContext::snapshot();
        let all = CliListAgentsRuntime::for_context(&main, plane.clone())
            .unwrap()
            .list_descendants()
            .unwrap();
        assert_eq!(all.len(), 5);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn local_send_message_is_scoped_to_descendants_and_immediate_parent() {
        let root =
            std::env::temp_dir().join(format!("poem-send-message-scope-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "parent-message-scope");
        let plane = &h.control_plane;
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.launch("l-root", None, spec("root")).unwrap();
        plane.launch("l-a", Some(&id("root")), spec("a")).unwrap();
        plane
            .launch("l-a-child", Some(&id("a")), spec("a-child"))
            .unwrap();
        plane.launch("l-b", Some(&id("root")), spec("b")).unwrap();

        let mut child_context = CliContext::snapshot();
        child_context.agent_worker_name = Some("a".to_string());
        let child_runtime = CliSendMessageAgentRuntime::for_context(&child_context, plane.clone());
        let own_descendant = child_runtime
            .deliver_to_agent(&SendMessageAgentRequest {
                to: "a-child".to_string(),
                message: "continue".to_string(),
            })
            .unwrap();
        assert_eq!(own_descendant, SendMessageAgentRuntimeResult::Queued);
        assert!(
            child_runtime
                .deliver_to_agent(&SendMessageAgentRequest {
                    to: "b".to_string(),
                    message: "cross-branch".to_string(),
                })
                .is_err(),
            "a child must not message a sibling branch"
        );
        assert_eq!(
            child_runtime
                .deliver_to_agent(&SendMessageAgentRequest {
                    to: "root".to_string(),
                    message: "to-parent".to_string(),
                })
                .unwrap(),
            SendMessageAgentRuntimeResult::Queued
        );
        assert!(
            child_runtime
                .deliver_to_agent(&SendMessageAgentRequest {
                    to: "main".into(),
                    message: "skip-parent".into()
                })
                .is_err()
        );
        assert_eq!(
            child_runtime
                .deliver_to_agent(&SendMessageAgentRequest {
                    to: "parent".into(),
                    message: "parent-alias".into()
                })
                .unwrap(),
            SendMessageAgentRuntimeResult::Queued
        );

        let main_runtime =
            CliSendMessageAgentRuntime::for_context(&CliContext::snapshot(), plane.clone());
        assert_eq!(
            main_runtime
                .deliver_to_agent(&SendMessageAgentRequest {
                    to: "b".to_string(),
                    message: "parent-coordination".to_string(),
                })
                .unwrap(),
            SendMessageAgentRuntimeResult::Queued
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn reported_tool_failures_main_reports_are_durable_idempotent_and_scoped() {
        let root = std::env::temp_dir().join(format!("poem-main-report-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "main-report-regression");
        let sender = AgentId::new("reporter").unwrap();
        h.control_plane
            .launch("launch-reporter", None, spec("reporter"))
            .unwrap();
        let mut context = CliContext::snapshot();
        context.agent_worker_name = Some(sender.as_str().into());
        let runtime = CliSendMessageAgentRuntime::for_context(&context, h.control_plane.clone());
        let request = SendMessageAgentRequest {
            to: "main".into(),
            message: "verified child report".into(),
        };
        let first = runtime
            .deliver_to_agent_with_invocation_id(&request, "report-call")
            .unwrap();
        assert_eq!(first.outcome, SendMessageAgentRuntimeResult::ReportedToMain);
        assert_eq!(
            runtime
                .deliver_to_agent_with_invocation_id(&request, "report-call")
                .unwrap(),
            first
        );
        let snapshot = h.supervisor.snapshot().unwrap();
        assert_eq!(snapshot.main_reports.len(), 1);
        let restored = poem_agent::AgentOrchestrator::from_snapshot(snapshot)
            .unwrap()
            .snapshot();
        assert_eq!(restored.main_reports[0].content, request.message);
        let changed = SendMessageAgentRequest {
            message: "changed".into(),
            ..request.clone()
        };
        assert!(
            runtime
                .deliver_to_agent_with_invocation_id(&changed, "report-call")
                .is_err()
        );
        h.control_plane.cancel("stop-reporter", &sender).unwrap();
        assert!(
            runtime
                .deliver_to_agent_with_invocation_id(&request, "another-call")
                .is_err()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn local_send_message_replays_are_idempotent_but_distinct_invocations_are_preserved() {
        let root =
            std::env::temp_dir().join(format!("poem-send-message-replay-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "parent-message-replay");
        let parent = AgentId::new("lead").unwrap();
        let target = AgentId::new("worker").unwrap();
        h.control_plane
            .launch("launch-lead", None, spec("lead"))
            .unwrap();
        h.control_plane
            .launch("launch-worker", Some(&parent), spec("worker"))
            .unwrap();
        let runtime = CliSendMessageAgentRuntime::for_context(
            &CliContext::snapshot(),
            h.control_plane.clone(),
        );
        let request = |message: &str| SendMessageAgentRequest {
            to: "worker".to_string(),
            message: message.to_string(),
        };

        let first_result = runtime
            .deliver_to_agent_with_invocation_id(&request("first"), "tool-call-1")
            .unwrap();
        assert_eq!(first_result.outcome, SendMessageAgentRuntimeResult::Queued);
        let first_message_id = first_result
            .message_id
            .expect("durable local delivery returns receipt id");
        let replay = runtime
            .deliver_to_agent_with_invocation_id(&request("first"), "tool-call-1")
            .unwrap();
        assert_eq!(replay.outcome, SendMessageAgentRuntimeResult::Queued);
        assert_eq!(
            replay.message_id.as_deref(),
            Some(first_message_id.as_str())
        );
        // Reusing a tool id with changed content must not report the original
        // event as success while silently dropping the new payload.
        let changed = runtime
            .deliver_to_agent_with_invocation_id(&request("changed payload"), "tool-call-1")
            .unwrap();
        assert_eq!(changed.outcome, SendMessageAgentRuntimeResult::Queued);
        let changed_id = changed
            .message_id
            .expect("changed payload returns a distinct receipt id");
        assert_ne!(changed_id, first_message_id);
        let second_call = runtime
            .deliver_to_agent_with_invocation_id(&request("first"), "tool-call-2")
            .unwrap();
        assert_eq!(second_call.outcome, SendMessageAgentRuntimeResult::Queued);
        let second_call_id = second_call
            .message_id
            .expect("new call returns a receipt id");
        assert_ne!(second_call_id, first_message_id);

        let first = h
            .control_plane
            .lease_next_pending("lease-1", &target)
            .unwrap()
            .unwrap();
        assert_eq!(first.content, "first");
        assert_eq!(first.message_id, first_message_id);
        h.control_plane
            .ack_pending("ack-1", &target, first.message_id)
            .unwrap();
        let second = h
            .control_plane
            .lease_next_pending("lease-2", &target)
            .unwrap()
            .unwrap();
        assert_eq!(second.content, "changed payload");
        assert_eq!(second.message_id, changed_id);
        h.control_plane
            .ack_pending("ack-2", &target, second.message_id)
            .unwrap();
        let third = h
            .control_plane
            .lease_next_pending("lease-3", &target)
            .unwrap()
            .unwrap();
        assert_eq!(third.content, "first");
        assert_eq!(third.message_id, second_call_id);
        h.control_plane
            .ack_pending("ack-3", &target, third.message_id)
            .unwrap();
        assert!(
            h.control_plane
                .lease_next_pending("lease-empty", &target)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn local_send_message_reopens_completed_agent_and_returns_durable_receipt() {
        let root =
            std::env::temp_dir().join(format!("poem-send-message-reopen-{}", uuid::Uuid::new_v4()));
        let handles = handles(&root, "parent-message-reopen");
        let target = AgentId::new("completed-worker").unwrap();
        handles
            .control_plane
            .launch("launch-completed-worker", None, spec(target.as_str()))
            .unwrap();
        handles
            .control_plane
            .complete("complete-worker", &target, Some("first result".into()))
            .unwrap();
        {
            let mut tasks = handles.task_manager.lock().unwrap();
            tasks
                .create_local_agent_for_lifecycle(
                    poem_task::TaskId::new(target.as_str()).unwrap(),
                    "worker task",
                    "initial prompt",
                    true,
                    true,
                )
                .unwrap();
            tasks
                .mark_agent_completed_for_lifecycle(
                    &poem_task::TaskId::new(target.as_str()).unwrap(),
                )
                .unwrap();
            tasks.save_snapshot(&handles.task_snapshot_path()).unwrap();
        }

        let resumed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let resumed_callback = resumed.clone();
        let callback_handles = handles.clone();
        let runtime = CliSendMessageAgentRuntime::for_context(
            &CliContext::snapshot(),
            handles.control_plane.clone(),
        )
        .with_completed_agent_resumer(std::sync::Arc::new(
            move |agent_id, message_id, message| {
                let reopened = super::queue_or_reopen_agent_followup_in_session(
                    &callback_handles,
                    agent_id,
                    message_id,
                    message,
                )?;
                assert!(reopened);
                resumed_callback.store(true, std::sync::atomic::Ordering::SeqCst);
                Ok(())
            },
        ));
        let request = SendMessageAgentRequest {
            to: target.as_str().to_string(),
            message: "please continue from the previous result".to_string(),
        };
        let first = runtime
            .deliver_to_agent_with_invocation_id(&request, "follow-up-tool-call")
            .unwrap();
        assert_eq!(first.outcome, SendMessageAgentRuntimeResult::Queued);
        let message_id = first
            .message_id
            .expect("reopened local message has a receipt id");
        assert!(resumed.load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            handles.control_plane.snapshot(&target).unwrap().state,
            poem_agent::ControlAgentState::Running
        );
        assert_eq!(
            handles
                .task_manager
                .lock()
                .unwrap()
                .get(&poem_task::TaskId::new(target.as_str()).unwrap())
                .unwrap()
                .status,
            poem_task::TaskStatus::Running
        );
        let receipt = handles
            .control_plane
            .pending_message_status(&target, &message_id)
            .unwrap()
            .expect("follow-up must be durable before resume");
        assert_eq!(receipt.acked_at_ms, None);

        // A concurrent sender may have observed Completed before the first sender's
        // reopen commit. Its serialized follow-up must queue on the now-running worker,
        // without attempting a second lifecycle reopen or scheduling another worker.
        assert!(
            !super::queue_or_reopen_agent_followup_in_session(
                &handles,
                &target,
                "send-message:concurrent-follow-up",
                "another follow-up",
            )
            .unwrap()
        );
        assert!(
            handles
                .control_plane
                .pending_message_status(&target, "send-message:concurrent-follow-up")
                .unwrap()
                .is_some()
        );

        let replay = runtime
            .deliver_to_agent_with_invocation_id(&request, "follow-up-tool-call")
            .unwrap();
        assert_eq!(replay.message_id.as_deref(), Some(message_id.as_str()));
        assert_eq!(
            handles
                .control_plane
                .pending_message_status(&target, &message_id)
                .unwrap()
                .unwrap()
                .delivery_attempts,
            0,
            "tool-call replay must not duplicate or consume the queued follow-up"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn agent_task_visibility_tracks_the_live_subtree_and_rejects_siblings() {
        let root =
            std::env::temp_dir().join(format!("poem-agent-task-scope-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "parent-agent-task-scope");
        let plane = &h.control_plane;
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.launch("l-root", None, spec("root")).unwrap();
        plane.launch("l-a", Some(&id("root")), spec("a")).unwrap();
        plane.launch("l-b", Some(&id("root")), spec("b")).unwrap();
        plane.launch("l-a1", Some(&id("a")), spec("a1")).unwrap();

        let mut context = CliContext::snapshot();
        context.agent_worker_name = Some("a".to_string());
        let visibility = CliAgentTaskVisibility::for_context(&context, plane.clone());
        assert!(
            poem_tools::additional_tools::AgentTaskVisibility::can_access_agent_task(
                &visibility,
                "a"
            )
        );
        assert!(
            poem_tools::additional_tools::AgentTaskVisibility::can_access_agent_task(
                &visibility,
                "a1"
            )
        );
        for hidden in ["root", "b", "missing"] {
            assert!(
                !poem_tools::additional_tools::AgentTaskVisibility::can_access_agent_task(
                    &visibility,
                    hidden
                )
            );
        }
        // Scope is resolved dynamically, so a child launched after registry creation is visible.
        plane.launch("l-a2", Some(&id("a")), spec("a2")).unwrap();
        assert!(
            poem_tools::additional_tools::AgentTaskVisibility::can_access_agent_task(
                &visibility,
                "a2"
            )
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn task_stop_is_scoped_to_the_callers_descendants_but_main_session_keeps_control() {
        let root =
            std::env::temp_dir().join(format!("poem-stop-agent-scope-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "parent-stop-scope");
        let plane = &h.control_plane;
        let id = |name: &str| AgentId::new(name).unwrap();
        plane.launch("l-root", None, spec("root")).unwrap();
        plane.launch("l-a", Some(&id("root")), spec("a")).unwrap();
        plane
            .launch("l-a-child", Some(&id("a")), spec("a-child"))
            .unwrap();
        plane.launch("l-b", Some(&id("root")), spec("b")).unwrap();

        assert!(authorize_agent_stop_scope(Some("a"), plane, "a-child").is_ok());
        assert!(authorize_agent_stop_scope(Some("a"), plane, "b").is_err());
        assert!(authorize_agent_stop_scope(Some("a"), plane, "root").is_err());
        assert!(authorize_agent_stop_scope(None, plane, "b").is_ok());
        assert!(authorize_agent_stop_scope(Some(" "), plane, "b").is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    /// 伪造/损坏的身份不得退化成"主会话"：非法 agent id 时根本不构造运行时（因而不注册工具）。
    #[test]
    fn an_invalid_caller_identity_yields_no_runtime_instead_of_the_whole_tree() {
        let root =
            std::env::temp_dir().join(format!("poem-list-agents-bad-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "parent-bad");
        h.control_plane
            .launch("l-lead", None, spec("lead"))
            .unwrap();
        let mut bad = CliContext::snapshot();
        bad.agent_worker_name = Some("   ".to_string()); // 空白名字：AgentId::new 拒绝
        assert!(CliListAgentsRuntime::for_context(&bad, h.control_plane.clone()).is_none());
        // 一个在日志里不存在的合法 id：返回空，而不是全部。
        let mut stranger = CliContext::snapshot();
        stranger.agent_worker_name = Some("not-in-this-session".to_string());
        let seen = CliListAgentsRuntime::for_context(&stranger, h.control_plane.clone())
            .unwrap()
            .list_descendants()
            .unwrap();
        assert!(seen.is_empty(), "{:?}", ids(&seen));
        let _ = std::fs::remove_dir_all(root);
    }

    /// 状态词汇是对模型的接口：用测试锁住每个值，改动必须是有意的。
    #[test]
    fn state_labels_are_a_stable_explicit_vocabulary() {
        use poem_agent::ControlAgentState as S;
        let expected = [
            (S::Registered, "registered"),
            (S::Running, "running"),
            (S::Suspended, "waiting"),
            (S::Completed, "completed"),
            (S::Failed, "failed"),
            (S::Cancelled, "cancelled"),
            (S::Closed, "closed"),
        ];
        for (state, label) in expected {
            assert_eq!(super::list_agents_state_label(state), label);
        }
        // 全部是小写 ASCII 单词，且互不相同；不会出现 Debug 格式的 "Running"/"Suspended"。
        let labels: std::collections::BTreeSet<_> =
            expected.iter().map(|(_, label)| *label).collect();
        assert_eq!(labels.len(), expected.len());
        assert!(
            labels
                .iter()
                .all(|label| label.chars().all(|c| c.is_ascii_lowercase()))
        );
        // 只有终态与非终态的划分与控制平面一致：waiting 不是终态。
        for (state, label) in expected {
            let terminal = ["completed", "failed", "cancelled", "closed"].contains(&label);
            assert_eq!(state.is_terminal(), terminal, "{label}");
        }
    }

    /// 端到端：真实日志里的状态经过映射后，工具看到的是小写词汇，而不是内部枚举名。
    #[test]
    fn listing_reports_labels_not_internal_enum_names() {
        let root =
            std::env::temp_dir().join(format!("poem-list-agents-state-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "parent-state");
        h.control_plane
            .launch("l-lead", None, spec("lead"))
            .unwrap();
        h.control_plane
            .launch("l-kid", Some(&AgentId::new("lead").unwrap()), spec("kid"))
            .unwrap();
        let seen =
            CliListAgentsRuntime::for_context(&CliContext::snapshot(), h.control_plane.clone())
                .unwrap()
                .list_descendants()
                .unwrap();
        assert!(!seen.is_empty());
        for item in &seen {
            assert!(
                [
                    "registered",
                    "running",
                    "waiting",
                    "completed",
                    "failed",
                    "cancelled",
                    "closed"
                ]
                .contains(&item.state.as_str()),
                "unexpected state {:?}",
                item.state
            );
            assert!(
                item.state.chars().all(|c| c.is_ascii_lowercase()),
                "{:?}",
                item.state
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn listing_never_exposes_prompts() {
        let root =
            std::env::temp_dir().join(format!("poem-list-agents-meta-{}", uuid::Uuid::new_v4()));
        let h = handles(&root, "parent-meta");
        h.control_plane
            .launch("l-lead", None, spec("lead"))
            .unwrap();
        h.control_plane
            .launch("l-kid", Some(&AgentId::new("lead").unwrap()), spec("kid"))
            .unwrap();
        let seen =
            CliListAgentsRuntime::for_context(&CliContext::snapshot(), h.control_plane.clone())
                .unwrap()
                .list_descendants()
                .unwrap();
        assert!(!format!("{seen:?}").contains("SECRET-PROMPT"), "{seen:?}");
        let _ = std::fs::remove_dir_all(root);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AgentUsage, CliAgentRuntime, SubagentQueryExecutor, agent_child_model_choice,
        agent_output_text, agent_skill_preload_messages, arm_agent_wall_time_deadline,
        capability_policy_for_agent_launch, context_for_agent_launch, load_subagent_history,
        load_subagent_transcript_snapshot, merge_agent_mcp_servers_into_child_context,
        path_is_within, release_agent_query_budget, remove_current_agent_prompt_from_history,
        reserve_agent_query_budget, resolve_agent_launch_cwd, restricted_child_permission_mode,
        run_background_agent_lifecycle, run_subagent_query_and_finalize, save_subagent_history,
        strip_verbatim_prefix, validate_required_agent_mcp_servers,
    };

    /// 工具层取消必须传播到子代理的查询取消令牌（前台子代理可取消的基础）。
    #[test]
    fn tool_control_bridge_cancels_the_agent_token() {
        let control = poem_tools::ToolExecutionControl::new();
        let cancellation = poem_core::CancellationToken::new();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        super::spawn_tool_control_bridge(control.clone(), cancellation.clone(), done.clone());
        control.cancel();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !cancellation.is_cancelled() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(cancellation.is_cancelled());
        done.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    #[test]
    fn agent_model_selection_is_scoped_persistent_and_used_by_followups() {
        let root = tempfile::tempdir().unwrap();
        let mut parent = crate::CliContext::snapshot().with_workspace_root(root.path());
        parent.runtime_config.project.api.model = Some("parent-model".into());
        let session = poem_protocol::SessionId::new("model-selection-parent").unwrap();
        let tasks_root = root.path().join("sessions/model-selection-parent/tasks");
        let handles = parent
            .session_agent_state
            .handles_for_session(&session, tasks_root.clone())
            .unwrap();
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        request.name = "model-child".into();
        request.model = Some("launch-model".into());
        let agent_id = poem_agent::AgentId::new(&request.name).unwrap();
        handles
            .control_plane
            .launch(
                "launch-model-child",
                None,
                super::agent_spec_from_launch_request(&request, agent_id.clone()),
            )
            .unwrap();
        {
            let mut manager = handles.task_manager.lock().unwrap();
            let task_id = poem_task::TaskId::new(agent_id.as_str()).unwrap();
            manager
                .create_local_agent_for_lifecycle(
                    task_id.clone(),
                    "model selection",
                    "follow up",
                    true,
                    true,
                )
                .unwrap();
            manager
                .set_metadata(
                    &task_id,
                    "agentLaunchRequest",
                    serde_json::to_value(&request).unwrap(),
                )
                .unwrap();
            manager
                .save_snapshot(&handles.task_snapshot_path())
                .unwrap();
        }
        let context = super::scoped_agent_context(Arc::new(parent.clone()), &handles);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let observed = seen.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(move |context, _, prompt, mut history, _, _, _| {
                observed
                    .lock()
                    .unwrap()
                    .push(context.runtime_config.project.api.model.clone());
                assert_eq!(
                    context.runtime_config_overrides.model,
                    context.runtime_config.project.api.model
                );
                let message = Message::text(MessageRole::Assistant, "ok");
                history.push(Message::text(MessageRole::User, prompt));
                history.push(message.clone());
                Ok((vec![QueryEvent::Message { message }], history))
            }),
        };
        for model in ["custom/model-one", "custom/model-two"] {
            super::set_agent_model_override_in_session(&handles, &agent_id, Some(model)).unwrap();
            run_subagent_query_and_finalize(
                &context,
                &executor,
                &request,
                &agent_id,
                false,
                Some(Vec::new()),
                None,
                poem_core::QueryControl::default(),
                None,
            )
            .unwrap();
            assert_eq!(
                load_subagent_transcript_snapshot(&context, agent_id.as_str())
                    .unwrap()
                    .model
                    .as_deref(),
                Some(model)
            );
        }
        assert_eq!(
            *seen.lock().unwrap(),
            vec![
                Some("custom/model-one".into()),
                Some("custom/model-two".into())
            ]
        );
        let restored =
            crate::session_agent_state::SessionAgentHandles::new(&session, tasks_root).unwrap();
        assert_eq!(
            super::agent_model_override_in_session(&restored, &agent_id)
                .unwrap()
                .as_deref(),
            Some("custom/model-two")
        );
        assert_eq!(
            parent.runtime_config.project.api.model.as_deref(),
            Some("parent-model")
        );
        assert!(
            super::set_agent_model_override_in_session(&handles, &agent_id, Some(" \n ")).is_err()
        );
        assert_eq!(
            super::agent_model_override_in_session(&handles, &agent_id)
                .unwrap()
                .as_deref(),
            Some("custom/model-two")
        );
        super::set_agent_model_override_in_session(&handles, &agent_id, None).unwrap();
        assert_eq!(
            super::agent_model_override_in_session(&handles, &agent_id).unwrap(),
            None
        );
    }

    #[test]
    fn child_provider_selection_applies_to_launch_followups_and_restored_ui() {
        let _env = crate::test_env::lock();
        let root = tempfile::tempdir().unwrap();
        // The test process already isolates user directories. Do not mutate its
        // environment while other worker tests are reading plugin/skill sources.
        let profile_path =
            poem_config::cache_migration::api_profiles_directory().join("api-profiles.json");
        struct RestoreProfiles(std::path::PathBuf, Option<Vec<u8>>);
        impl Drop for RestoreProfiles {
            fn drop(&mut self) {
                if let Some(bytes) = &self.1 {
                    let _ = std::fs::write(&self.0, bytes);
                } else {
                    let _ = std::fs::remove_file(&self.0);
                }
            }
        }
        let _restore = RestoreProfiles(profile_path.clone(), std::fs::read(&profile_path).ok());
        std::fs::create_dir_all(profile_path.parent().unwrap()).unwrap();
        std::fs::write(&profile_path, serde_json::to_vec(&serde_json::json!([
            {"id":"supplier-one","name":"Supplier One","provider":"openai","base_url":"https://one.test/v1","api_key":"CHILD_SECRET_ONE","model":"one-default"},
            {"id":"supplier-two","name":"Supplier Two","provider":"anthropic","base_url":"https://two.test","api_key":"CHILD_SECRET_TWO","model":"two-default","model_settings":{"custom/two":{"max_tokens":2048}}},
            {"id":"disabled","name":"Disabled","enabled":false,"provider":"openai","model":"disabled-model"}
        ])).unwrap()).unwrap();
        let mut parent = model_test_parent("responses", "responses", "parent-model");
        parent.workspace_root = root.path().into();
        let parent_api = parent.runtime_config.project.api.clone();
        let session = poem_protocol::SessionId::new("provider-parent").unwrap();
        let tasks_root = root.path().join("tasks");
        let handles = parent
            .session_agent_state
            .handles_for_session(&session, tasks_root.clone())
            .unwrap();
        let mut request =
            model_test_request(Some("custom/one"), Some("ignored-definition-default"));
        request.api_profile = Some("supplier-one".into());
        request.is_fork = true;
        request.query_source = Some("agent:builtin:fork".into());
        request.agent_definition = None;
        request.run_in_background = true;
        let agent_id = poem_agent::AgentId::new(&request.name).unwrap();
        handles
            .control_plane
            .launch(
                "provider-child",
                None,
                super::agent_spec_from_launch_request(&request, agent_id.clone()),
            )
            .unwrap();
        {
            let mut manager = handles.task_manager.lock().unwrap();
            let task_id = poem_task::TaskId::new(agent_id.as_str()).unwrap();
            manager
                .create_local_agent_for_lifecycle(
                    task_id.clone(),
                    "provider selection",
                    "follow up",
                    true,
                    true,
                )
                .unwrap();
            manager
                .set_metadata(
                    &task_id,
                    "agentLaunchRequest",
                    serde_json::to_value(&request).unwrap(),
                )
                .unwrap();
            manager
                .save_snapshot(&handles.task_snapshot_path())
                .unwrap();
        }
        let context = super::scoped_agent_context(Arc::new(parent.clone()), &handles);
        super::require_recoverable_background_task(&handles, &agent_id).unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let observed = seen.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(move |context, _, prompt, mut history, _, _, _| {
                let api = &context.runtime_config.project.api;
                assert_eq!(
                    &context
                        .runtime_config_overrides
                        .flag_settings
                        .as_ref()
                        .unwrap()
                        .api,
                    api
                );
                assert_eq!(context.runtime_config_overrides.api_key, api.api_key);
                assert_eq!(context.runtime_config_overrides.base_url, api.base_url);
                observed.lock().unwrap().push(api.clone());
                let message = Message::text(MessageRole::Assistant, "ok");
                history.push(Message::text(MessageRole::User, prompt));
                history.push(message.clone());
                Ok((vec![QueryEvent::Message { message }], history))
            }),
        };
        let run = || {
            run_subagent_query_and_finalize(
                &context,
                &executor,
                &request,
                &agent_id,
                false,
                Some(Vec::new()),
                None,
                poem_core::QueryControl::default(),
                None,
            )
            .unwrap()
        };
        run();
        let first = load_subagent_transcript_snapshot(&context, agent_id.as_str()).unwrap();
        assert_eq!(first.profile_id.as_deref(), Some("supplier-one"));
        assert_eq!(first.provider_name.as_deref(), Some("Supplier One"));
        assert_eq!(first.model.as_deref(), Some("custom/one"));
        let selection = super::AgentApiSelection {
            profile_id: Some("supplier-two".into()),
            model: Some("custom/two".into()),
        };
        super::set_agent_api_selection_in_session(&handles, &agent_id, &selection).unwrap();
        run();
        let restored =
            crate::session_agent_state::SessionAgentHandles::new(&session, tasks_root).unwrap();
        assert_eq!(
            super::agent_api_selection_in_session(&restored, &agent_id).unwrap(),
            selection
        );
        let snapshot = load_subagent_transcript_snapshot(&context, agent_id.as_str()).unwrap();
        assert_eq!(snapshot.profile_id.as_deref(), Some("supplier-two"));
        assert_eq!(snapshot.provider.as_deref(), Some("anthropic"));
        assert_eq!(snapshot.model.as_deref(), Some("custom/two"));
        assert!(
            !serde_json::to_string(&snapshot)
                .unwrap()
                .contains("CHILD_SECRET")
        );
        assert!(
            !std::fs::read_to_string(handles.task_snapshot_path())
                .unwrap()
                .contains("CHILD_SECRET")
        );
        super::set_agent_api_selection_in_session(
            &handles,
            &agent_id,
            &super::AgentApiSelection {
                profile_id: Some(String::new()),
                model: None,
            },
        )
        .unwrap();
        run();
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].api_key.as_deref(), Some("CHILD_SECRET_ONE"));
        assert_eq!(seen[0].base_url.as_deref(), Some("https://one.test/v1"));
        assert_eq!(seen[0].format, "openai");
        assert_eq!(seen[1].api_key.as_deref(), Some("CHILD_SECRET_TWO"));
        assert_eq!(seen[1].base_url.as_deref(), Some("https://two.test"));
        assert_eq!(seen[1].format, "anthropic");
        assert_eq!(seen[1].max_tokens, Some(2048));
        assert_eq!(seen[2], parent_api);
        assert_eq!(parent.runtime_config.project.api, parent_api);
        for selector in ["missing", "disabled"] {
            let mut child = parent.clone();
            assert!(
                super::apply_agent_api_selection(
                    &parent,
                    &mut child,
                    Some(&request),
                    &super::AgentApiSelection {
                        profile_id: Some(selector.into()),
                        model: None
                    }
                )
                .is_err()
            );
        }
    }

    #[test]
    fn nested_child_tools_share_the_parent_control_plane_and_original_workspace() {
        let root =
            std::env::temp_dir().join(format!("poem-nested-shared-state-{}", uuid::Uuid::new_v4()));
        let parent = crate::CliContext::snapshot().with_workspace_root(root.clone());
        let parent_session = poem_protocol::SessionId::new("shared-parent").unwrap();
        let handles = parent
            .session_agent_state
            .handles_for_session(
                &parent_session,
                root.join(".poemai/sessions/shared-parent/tasks"),
            )
            .unwrap();
        let parent_id = poem_agent::AgentId::new("parent-worker").unwrap();
        let spec = |id| poem_agent::AgentSpec {
            id,
            role: "test".into(),
            prompt: "test".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        handles
            .control_plane
            .launch("launch-parent", None, spec(parent_id.clone()))
            .unwrap();
        let scoped = super::scoped_agent_context(std::sync::Arc::new(parent), &handles);
        let mut child = (*scoped)
            .clone()
            .with_workspace_root(root.join("isolated-child-cwd"));
        child.agent_worker_name = Some(parent_id.as_str().into());
        let restored = crate::runtime::runtime_agent_session_handles(
            &child,
            &poem_protocol::SessionId::new("subagent-child-query").unwrap(),
        )
        .unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &handles.control_plane,
            &restored.control_plane
        ));
        assert_eq!(restored.session_id, parent_session);
        assert_eq!(restored.task_snapshot_path(), handles.task_snapshot_path());
        let nested_id = poem_agent::AgentId::new("nested-worker").unwrap();
        restored
            .control_plane
            .launch("launch-nested", Some(&parent_id), spec(nested_id.clone()))
            .unwrap();
        restored
            .control_plane
            .queue_pending(
                "message-to-parent",
                "from-nested",
                &parent_id,
                "nested report",
            )
            .unwrap();
        assert!(
            handles
                .orchestrator
                .lock()
                .unwrap()
                .get(&nested_id)
                .is_some()
        );
        assert_eq!(
            handles
                .orchestrator
                .lock()
                .unwrap()
                .pending_message_count(&parent_id)
                .unwrap(),
            1
        );
        drop(restored);
        drop(child);
        drop(scoped);
        drop(handles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn same_child_name_in_different_parent_sessions_has_isolated_durable_history() {
        let root =
            std::env::temp_dir().join(format!("poem-child-isolation-{}", uuid::Uuid::new_v4()));
        let mut first = crate::CliContext::snapshot().with_workspace_root(root.clone());
        first
            .config
            .insert("currentSessionId".into(), "parent-one".into());
        let mut second = first.clone();
        second
            .config
            .insert("currentSessionId".into(), "parent-two".into());
        let agent = poem_agent::AgentId::new("reviewer").unwrap();
        let a = super::subagent_session_id(&first, &agent).unwrap();
        let b = super::subagent_session_id(&second, &agent).unwrap();
        assert_ne!(a, b);
        for (id, prompt) in [(&a, "one"), (&b, "two")] {
            let mut journal =
                crate::subagent_transcript::AgentEventJournal::open(&root, id.as_str(), prompt)
                    .unwrap();
            journal
                .append(serde_json::json!({"type":"round_finished"}))
                .unwrap();
        }
        assert_eq!(
            load_subagent_transcript_snapshot(&first, "reviewer")
                .unwrap()
                .events[0]["prompt"],
            "one"
        );
        assert_eq!(
            load_subagent_transcript_snapshot(&second, "reviewer")
                .unwrap()
                .events[0]["prompt"],
            "two"
        );
        let unsafe_id =
            super::subagent_session_id(&first, &poem_agent::AgentId::new("../../outside").unwrap())
                .unwrap();
        assert!(!unsafe_id.as_str().contains('/'));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn real_http_child_stream_reaches_journal_and_parent_callback_before_completion() {
        use std::io::{Read, Write};
        let root = std::env::temp_dir().join(format!("poem-child-sse-{}", uuid::Uuid::new_v4()));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let (release, gate) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(error) => panic!("child stream fixture received no request: {error}"),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let count = socket.read(&mut chunk).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&chunk[..count]);
                if let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]);
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").unwrap();
            socket.write_all("data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"子 Agent 实时响应\"},\"finish_reason\":null}]}\n\n".as_bytes()).unwrap();
            socket.flush().unwrap();
            let _ = gate.recv_timeout(std::time::Duration::from_secs(5));
            let _ = socket.write_all(b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n");
        });
        let mut parent = crate::CliContext::snapshot().with_workspace_root(root.clone());
        parent.runtime_config.project.api.provider = Some("openai".into());
        parent.runtime_config.project.api.format = "openai".into();
        parent.runtime_config.project.api.base_url = Some(format!("http://{address}"));
        parent.runtime_config.project.api.api_key = Some("fixture-only".into());
        parent.runtime_config.project.api.model = Some("fixture-child".into());
        parent.runtime_config.project.api.retry_count = Some(0);
        parent.runtime_config.project.api.timeout_ms = Some(5000);
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        request.name = "http-child".into();
        request.model = Some("fixture-child".into());
        request.allowed_tools = Some(vec!["Read".into()]);
        let (seen, received) = std::sync::mpsc::channel();
        let executor = SubagentQueryExecutor::from_cli_core_with_agent_callback(
            None,
            Some(std::sync::Arc::new(move |id, event| {
                if matches!(event, poem_protocol::QueryEvent::AssistantDelta { .. }) {
                    let _ = seen.send(id.to_string());
                }
            })),
        );
        let worker = std::thread::spawn(move || {
            run_subagent_query_and_finalize(
                &parent,
                &executor,
                &request,
                &poem_agent::AgentId::new("http-child").unwrap(),
                true,
                None,
                None,
                poem_core::QueryControl::default(),
                None,
            )
        });
        let observed = received.recv_timeout(std::time::Duration::from_secs(3));
        let events = crate::subagent_transcript::load_events(&root, "subagent-http-child").unwrap();
        let still_running = !worker.is_finished();
        let _ = release.send(());
        server.join().unwrap();
        let result = worker.join().unwrap();
        assert_eq!(observed.unwrap(), "http-child");
        assert!(
            still_running,
            "parent callback must receive the stream before completion"
        );
        assert!(
            events
                .iter()
                .any(|event| event["delta"] == "子 Agent 实时响应"),
            "journal must persist the same live event before UI callback"
        );
        result.unwrap();
        let restored =
            crate::subagent_transcript::load_events(&root, "subagent-http-child").unwrap();
        assert_eq!(restored.last().unwrap()["type"], "round_finished");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancelled_subagent_stream_keeps_partial_output_and_a_cancelled_round() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-stream-cancelled-{}",
            uuid::Uuid::new_v4()
        ));
        let parent = crate::CliContext::snapshot().with_workspace_root(root.clone());
        let request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        let executor = SubagentQueryExecutor {
            run: std::sync::Arc::new(move |_, _, _, _, _, _, callback| {
                let callback = callback.expect("durable callback");
                callback(&poem_protocol::QueryEvent::AssistantDelta {
                    text: "partial result".into(),
                });
                callback(&poem_protocol::QueryEvent::Error {
                    message: "cancelled".into(),
                    error_type: "cancelled".into(),
                });
                Err(crate::CliError::Cancelled)
            }),
        };
        let error = run_subagent_query_and_finalize(
            &parent,
            &executor,
            &request,
            &poem_agent::AgentId::new("stream-cancelled").unwrap(),
            true,
            None,
            None,
            poem_core::QueryControl::default(),
            None,
        )
        .err()
        .unwrap();
        assert_eq!(error, crate::CliError::Cancelled);
        let snapshot = load_subagent_transcript_snapshot(&parent, "stream-cancelled").unwrap();
        assert!(
            snapshot
                .events
                .iter()
                .any(|event| event["delta"] == "partial result")
        );
        assert!(
            snapshot
                .events
                .iter()
                .any(|event| event["type"] == "cancelled")
        );
        assert_eq!(snapshot.events.last().unwrap()["type"], "round_cancelled");
        assert!(
            !snapshot
                .events
                .iter()
                .any(|event| event["type"] == "round_failed")
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_subagent_stream_is_durable_before_executor_returns_and_uses_parent_root() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-stream-failure-{}",
            uuid::Uuid::new_v4()
        ));
        let parent = crate::CliContext::snapshot().with_workspace_root(root.clone());
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        request.cwd = Some("child-workspace".into());
        let observed_root = root.clone();
        let executor = SubagentQueryExecutor {
            run: std::sync::Arc::new(move |_, session, _, _, _, _, callback| {
                let callback = callback.expect("durable event callback must be installed");
                callback(&poem_protocol::QueryEvent::ThinkingDelta {
                    thinking: "执行前检查".into(),
                });
                let events =
                    crate::subagent_transcript::load_events(&observed_root, session.as_str())
                        .unwrap();
                assert_eq!(events.last().unwrap()["thinking"], "执行前检查");
                callback(&poem_protocol::QueryEvent::ToolFailed {
                    tool_use_id: poem_protocol::ToolUseId::new("failure-tool").unwrap(),
                    error: "real tool error".into(),
                });
                Err(crate::CliError::Config {
                    reason: "real provider failure".into(),
                })
            }),
        };
        let error = run_subagent_query_and_finalize(
            &parent,
            &executor,
            &request,
            &poem_agent::AgentId::new("stream-failure").unwrap(),
            true,
            None,
            None,
            poem_core::QueryControl::default(),
            None,
        )
        .err()
        .unwrap();
        assert!(error.to_string().contains("real provider failure"));
        let snapshot = load_subagent_transcript_snapshot(&parent, "stream-failure").unwrap();
        assert_eq!(snapshot.events.len(), 4);
        assert_eq!(snapshot.events[2]["error"], "real tool error");
        assert_eq!(snapshot.events[3]["type"], "round_failed");
        assert!(
            !root
                .join("child-workspace/.poemai/sessions/subagent-stream-failure/agent-events.jsonl")
                .exists()
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    use crate::command::AgentCapabilityPolicy;
    use poem_agent::{
        AgentBudget, AgentDefinition, AgentDefinitionSource, AgentId, ControlAgentState,
        DurableAgentControlPlane, DurableAgentSupervisor,
    };
    use poem_core::{PermissionResolver, SandboxPermissionResolver};
    use poem_protocol::{
        ContentBlock, Message, MessageRole, PermissionBehavior, PermissionRequest,
        PermissionResponse, QueryEvent, SandboxPermissionRequest, SandboxPermissionResponse,
        SessionId, ToolUseId,
    };
    use poem_tools::ToolError;
    use poem_tools::additional_tools::{AgentLaunchRequest, AgentSubagentContextPlan};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::thread;

    #[test]
    fn background_agent_task_result_extracts_text_blocks_instead_of_json_envelope() {
        let output = serde_json::json!({
            "status": "completed",
            "agentId": "quality-agent",
            "content": [
                {"type": "thinking", "thinking": "internal"},
                {"type": "text", "text": "quality findings"},
                {"type": "text", "text": "second paragraph"}
            ]
        });

        assert_eq!(
            agent_output_text(&output).as_deref(),
            Some("quality findings\nsecond paragraph")
        );
        assert_eq!(agent_output_text(&serde_json::json!({"content": []})), None);
    }

    #[test]
    fn independent_cancel_survives_foreground_and_background_worker_result_or_failure() {
        use crate::{CliContext, CliError};
        use poem_task::{TaskId, TaskManager};
        use std::time::Duration;
        for background in [false, true] {
            for failed in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let mut context =
                    CliContext::snapshot().with_workspace_root(root.path().to_path_buf());
                context.config.insert(
                    "agentTranscriptSessionsRoot".into(),
                    root.path().join("sessions").to_string_lossy().into_owned(),
                );
                let supervisor = Arc::new(
                    DurableAgentSupervisor::open(root.path().join("agent-supervisor.jsonl"))
                        .unwrap(),
                );
                let external = DurableAgentControlPlane::with_defaults(Arc::new(
                    DurableAgentSupervisor::open(supervisor.journal_path()).unwrap(),
                ));
                let mut request =
                    request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
                request.run_in_background = background;
                request.allowed_tools = Some(vec!["Read".into()]);
                let id = AgentId::new(&request.name).unwrap();
                let target = id.clone();
                let (entered_tx, entered_rx) = std::sync::mpsc::channel();
                let executor = SubagentQueryExecutor {
                    run: Arc::new(move |_, _, prompt, mut history, _, _, _| {
                        external
                            .cancel("independent-stop-before-return", &target)
                            .unwrap();
                        entered_tx.send(()).unwrap();
                        if failed {
                            return Err(CliError::Config {
                                reason: "provider failed after independent cancellation".into(),
                            });
                        }
                        let assistant = Message::text(MessageRole::Assistant, "late result");
                        history.push(Message::text(MessageRole::User, prompt));
                        history.push(assistant.clone());
                        Ok((vec![QueryEvent::Message { message: assistant }], history))
                    }),
                };
                let manager = Arc::new(Mutex::new(TaskManager::default()));
                let snapshot_path = root.path().join("tasks.json");
                let runtime = CliAgentRuntime::new(
                    Arc::new(context),
                    manager.clone(),
                    supervisor.clone(),
                    None,
                    snapshot_path.clone(),
                    Arc::new(executor),
                    Arc::new(AtomicBool::new(false)),
                );
                let launched =
                    poem_tools::additional_tools::AgentRuntime::launch_agent(&runtime, &request);
                if background {
                    launched.unwrap();
                    entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                    supervisor.with_agent_worker_lock(&id, || ()).unwrap();
                    let task = manager
                        .lock()
                        .unwrap()
                        .get(&TaskId::new(&request.name).unwrap())
                        .unwrap()
                        .clone();
                    assert_eq!(task.status, poem_task::TaskStatus::Stopped);
                    assert_eq!(
                        TaskManager::load_snapshot(&snapshot_path)
                            .unwrap()
                            .get(&task.id)
                            .unwrap()
                            .status,
                        poem_task::TaskStatus::Stopped
                    );
                } else {
                    assert!(
                        matches!(launched, Err(ToolError::Cancelled)),
                        "foreground must report cancellation instead of late success or failure"
                    );
                }
                let run = supervisor.snapshot().unwrap().runs.remove(0);
                assert_eq!(run.status, poem_agent::AgentStatus::Cancelled);
                assert!(
                    run.error.is_none(),
                    "late local errors must not replace the cancellation decision"
                );
                assert!(
                    run.output.is_empty(),
                    "late output must not become the accepted result"
                );
                assert!(run.control_budget_reservations.is_empty());
            }
        }
    }

    #[test]
    fn missing_subagent_transcript_is_reported_instead_of_returning_empty_success() {
        let root = std::env::temp_dir().join(format!(
            "poem-missing-subagent-transcript-{}",
            uuid::Uuid::new_v4()
        ));
        let context = crate::CliContext::snapshot().with_workspace_root(root.clone());
        let error = load_subagent_transcript_snapshot(&context, "missing-agent")
            .expect_err("missing transcript must fail explicitly");
        let reason = error.to_string();
        assert!(reason.contains("subagent transcript not found"), "{reason}");
        assert!(reason.contains("subagent-missing-agent"), "{reason}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn agent_usage_cost_uses_configured_input_and_output_prices() {
        let mut context = crate::CliContext::snapshot();
        context.runtime_config.project.api.input_price_per_million = Some(2.0);
        context.runtime_config.project.api.output_price_per_million = Some(3.0);
        let usage = AgentUsage {
            input_tokens: 250_000,
            output_tokens: 100_000,
            ..Default::default()
        };

        assert_eq!(usage.total_tokens(), 350_000);
        assert!((usage.cost_usd(&context) - 0.8).abs() < f64::EPSILON);
    }

    #[test]
    fn agent_usage_counts_new_context_not_resent_history() {
        // 每个模型步骤都重发完整历史：输入规模 10k -> 12k -> 15k。
        let mut usage = AgentUsage::default();
        usage.record_request(10_000, 100);
        usage.record_request(12_000, 200);
        usage.record_request(15_000, 300);
        // 旧口径是 37_000；新增上下文只有 15_000。
        assert_eq!(usage.input_tokens, 15_000);
        assert_eq!(usage.output_tokens, 600);
        assert_eq!(usage.total_tokens(), 15_600);
    }

    #[test]
    fn agent_usage_does_not_go_negative_or_double_count_after_compaction() {
        let mut usage = AgentUsage::default();
        usage.record_request(90_000, 500);
        // 上下文被压缩，下一次请求更小：不计负数。
        usage.record_request(40_000, 400);
        assert_eq!(usage.input_tokens, 90_000);
        // 压缩后继续增长：只计相对压缩后规模的增量。
        usage.record_request(46_000, 300);
        assert_eq!(usage.input_tokens, 96_000);
    }

    #[test]
    fn real_session_agent_stays_far_below_the_one_million_token_budget() {
        // 取自真实会话 35b50728 里 tui-frontend 子智能体的 94 轮用量形态：
        // 上下文从约 2.3 万逐步增长到 10.3 万。旧口径累计 676 万，把 100 万预算误判为耗尽。
        let mut usage = AgentUsage::default();
        let mut input = 23_548u64;
        let mut old_sum = 0u64;
        for turn in 0..94u64 {
            usage.record_request(input, 400);
            old_sum += input;
            input = (input + 850).min(103_469 + turn % 3);
        }
        assert!(old_sum > 1_000_000, "旧口径会超限，复现问题：{old_sum}");
        assert!(
            usage.total_tokens() < 200_000,
            "新口径应远低于预算：{}",
            usage.total_tokens()
        );
    }

    #[test]
    fn resumed_round_usage_is_added_once_per_round() {
        let mut first = AgentUsage::default();
        first.record_request(20_000, 100);
        first.record_request(25_000, 100);
        let mut second = AgentUsage::default();
        second.record_request(26_000, 50);
        let merged = first.saturating_add(second);
        assert_eq!(merged.input_tokens, 25_000 + 26_000);
        assert_eq!(merged.output_tokens, 250);
    }

    #[test]
    fn wall_time_watchdog_cancels_query_and_durable_agent() {
        let root =
            std::env::temp_dir().join(format!("poem-agent-deadline-{}", uuid::Uuid::new_v4()));
        let supervisor = Arc::new(DurableAgentSupervisor::open(root.join("agent.jsonl")).unwrap());
        let plane = Arc::new(
            DurableAgentControlPlane::new(
                supervisor,
                AgentBudget {
                    max_depth: 1,
                    max_concurrent_children: 1,
                    max_tokens: 100,
                    max_cost_usd: 1.0,
                    max_wall_time: std::time::Duration::from_millis(10),
                },
                1,
            )
            .unwrap(),
        );
        let agent_id = AgentId::new("deadline-agent").unwrap();
        plane
            .launch(
                "launch-deadline-agent",
                None,
                poem_agent::AgentSpec {
                    id: agent_id.clone(),
                    role: "worker".to_string(),
                    prompt: "work".to_string(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        let (control, _deadline_guard) =
            arm_agent_wall_time_deadline(plane.clone(), agent_id.clone());
        thread::sleep(std::time::Duration::from_millis(80));

        assert!(control.cancellation_token.is_cancelled());
        assert_eq!(
            plane.snapshot(&agent_id).unwrap().state,
            ControlAgentState::Cancelled
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn query_budget_reservation_caps_core_output_and_releases_on_failure_path() {
        let root =
            std::env::temp_dir().join(format!("poem-agent-reservation-{}", uuid::Uuid::new_v4()));
        let supervisor = Arc::new(DurableAgentSupervisor::open(root.join("agent.jsonl")).unwrap());
        let plane = DurableAgentControlPlane::new(
            supervisor,
            AgentBudget {
                max_depth: 1,
                max_concurrent_children: 1,
                max_tokens: 10_000,
                max_cost_usd: 1.0,
                max_wall_time: std::time::Duration::from_secs(60),
            },
            1,
        )
        .unwrap();
        let agent_id = AgentId::new("reservation-agent").unwrap();
        plane
            .launch(
                "launch-reservation-agent",
                None,
                poem_agent::AgentSpec {
                    id: agent_id.clone(),
                    role: "worker".to_string(),
                    prompt: "work".to_string(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        let mut context = crate::CliContext::snapshot();
        context.runtime_config.project.api.max_tokens = Some(64);
        let (control, reservation) = reserve_agent_query_budget(
            &plane,
            &context,
            &agent_id,
            &[],
            "short prompt",
            poem_core::QueryControl::default(),
        )
        .unwrap();

        assert_eq!(control.max_output_tokens_override, Some(64));
        assert!(plane.availability(&agent_id).unwrap().remaining_tokens < 10_000);
        release_agent_query_budget(&plane, &agent_id, &reservation);
        assert_eq!(
            plane.availability(&agent_id).unwrap().remaining_tokens,
            10_000
        );
        let _ = std::fs::remove_dir_all(root);
    }

    struct TestPermissionResolver;

    impl PermissionResolver for TestPermissionResolver {
        fn resolve(
            &self,
            request: &PermissionRequest,
            fallback: &PermissionBehavior,
        ) -> PermissionResponse {
            PermissionResponse::new(request.tool_use_id.clone(), fallback.clone(), None)
        }
    }

    struct TestSandboxPermissionResolver;

    impl SandboxPermissionResolver for TestSandboxPermissionResolver {
        fn resolve(&self, request: &SandboxPermissionRequest) -> SandboxPermissionResponse {
            SandboxPermissionResponse::from_request(request, false)
        }
    }

    pub(super) fn request_with_agent_definition(definition: AgentDefinition) -> AgentLaunchRequest {
        AgentLaunchRequest {
            name: "agent-1".to_string(),
            agent_type: definition.agent_type.clone(),
            agent_definition: Some(definition),
            description: "agent test".to_string(),
            prompt: "test".to_string(),
            run_in_background: false,
            model: None,
            allowed_tools: None,
            disallowed_tools: None,
            team_name: None,
            mode: None,
            isolation: None,
            cwd: None,
            is_fork: false,
            query_source: None,
            use_exact_tools: false,
            inherits_model: false,
            api_profile: None,
            fork_context_messages: Vec::new(),
            fork_prompt_messages: Vec::new(),
            fork_system_prompt_override: None,
            fork_exact_tool_names: Vec::new(),
            fork_parent_is_non_interactive_session: None,
            effort: None,
            fork_parent_thinking_config: None,
        }
    }

    #[test]
    fn audit_agent_first_read_returns_body_after_parent_read() {
        use poem_tools::additional_tools::{
            AgentSubagentContextInput, plan_agent_subagent_context,
        };
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("review.txt");
        std::fs::write(&path, "child must receive this complete body").unwrap();
        let mut parent = crate::CliContext::snapshot().with_workspace_root(root.path());
        parent.runtime_config.project.mcp_servers.clear();
        let read = poem_protocol::ToolUse::new(
            poem_protocol::ToolUseId::generated(),
            "Read",
            serde_json::json!({"file_path": path}).to_string(),
        )
        .unwrap();
        let registry =
            crate::runtime::try_default_tool_registry(&parent, &SessionId::generated(), None)
                .unwrap();
        let first = registry.execute(&read).unwrap();
        assert!(first.result.content.contains("child must receive"));
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        for is_fork in [false, true] {
            request.is_fork = is_fork;
            let plan = plan_agent_subagent_context(AgentSubagentContextInput {
                request: request.clone(),
                prompt_messages: Vec::new(),
                parent_is_non_interactive_session: Some(true),
                parent_thinking_config: None,
            });
            let child = context_for_agent_launch(&parent, &request, &plan);
            assert!(child.tool_read_file_state.cached_paths().is_empty());
            let registry =
                crate::runtime::try_default_tool_registry(&child, &SessionId::generated(), None)
                    .unwrap();
            let result = registry.execute(&read).unwrap();
            assert!(
                result.result.content.contains("child must receive"),
                "{}",
                result.result.content
            );
            assert!(!result.result.content.contains("file_unchanged"));
        }
        assert_eq!(parent.tool_read_file_state.cached_paths().len(), 1);
    }

    #[test]
    fn background_lifecycle_wakes_for_pending_message_arriving_after_initial_scan() {
        let root =
            std::env::temp_dir().join(format!("poem-agent-mailbox-wake-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut context = crate::CliContext::snapshot();
        context.workspace_root = root.clone();
        let supervisor = Arc::new(DurableAgentSupervisor::open(root.join("agent.jsonl")).unwrap());
        let plane =
            Arc::new(DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 2).unwrap());
        let definition = agent_definition_with_mcp(Vec::new());
        let mut request = request_with_agent_definition(definition);
        request.name = "mailbox-wake-agent".to_string();
        let agent_id = AgentId::new(request.name.clone()).unwrap();
        plane
            .launch(
                "launch-mailbox-wake-agent",
                None,
                super::agent_spec_from_launch_request(&request, agent_id.clone()),
            )
            .unwrap();

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_executor = calls.clone();
        let plane_for_executor = plane.clone();
        let agent_for_executor = agent_id.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(move |_, _, prompt, mut history, _, _, _callback| {
                if calls_for_executor.fetch_add(1, Ordering::SeqCst) == 0 {
                    let plane = plane_for_executor.clone();
                    let agent_id = agent_for_executor.clone();
                    thread::spawn(move || {
                        thread::sleep(std::time::Duration::from_millis(40));
                        plane
                            .queue_pending(
                                "late-pending-message",
                                "late-message-1",
                                &agent_id,
                                "continue after wake",
                            )
                            .unwrap();
                    });
                }
                let assistant = Message::text(MessageRole::Assistant, format!("handled:{prompt}"));
                history.push(Message::text(MessageRole::User, prompt));
                history.push(assistant.clone());
                Ok((vec![QueryEvent::Message { message: assistant }], history))
            }),
        };

        let result = run_background_agent_lifecycle(
            &context,
            &executor,
            plane.as_ref(),
            &request,
            &agent_id,
            None,
            poem_core::QueryControl::default(),
            false,
        )
        .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(result.output["prompt"], "continue after wake");
        assert!(
            plane
                .lease_next_pending("confirm-acked", &agent_id)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn background_lifecycle_drains_a_full_mailbox_burst_beyond_legacy_round_cap() {
        const MESSAGE_COUNT: usize = 40;
        let root =
            std::env::temp_dir().join(format!("poem-agent-mailbox-burst-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let mut context = crate::CliContext::snapshot();
        context.workspace_root = root.clone();
        let supervisor = Arc::new(DurableAgentSupervisor::open(root.join("agent.jsonl")).unwrap());
        let plane = Arc::new(
            DurableAgentControlPlane::new(supervisor, AgentBudget::default(), MESSAGE_COUNT)
                .unwrap(),
        );
        let definition = agent_definition_with_mcp(Vec::new());
        let mut request = request_with_agent_definition(definition);
        request.name = "mailbox-burst-agent".to_string();
        let agent_id = AgentId::new(request.name.clone()).unwrap();
        plane
            .launch(
                "launch-mailbox-burst-agent",
                None,
                super::agent_spec_from_launch_request(&request, agent_id.clone()),
            )
            .unwrap();

        for index in 0..MESSAGE_COUNT {
            plane
                .queue_pending(
                    format!("mailbox-burst-event-{index}"),
                    format!("mailbox-burst-message-{index}"),
                    &agent_id,
                    format!("message-{index}"),
                )
                .unwrap();
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_executor = calls.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(move |_, _, prompt, mut history, _, _, _callback| {
                calls_for_executor.fetch_add(1, Ordering::SeqCst);
                let assistant = Message::text(MessageRole::Assistant, format!("handled:{prompt}"));
                history.push(Message::text(MessageRole::User, prompt));
                history.push(assistant.clone());
                Ok((vec![QueryEvent::Message { message: assistant }], history))
            }),
        };

        let result = run_background_agent_lifecycle(
            &context,
            &executor,
            plane.as_ref(),
            &request,
            &agent_id,
            None,
            poem_core::QueryControl::default(),
            false,
        )
        .unwrap();

        assert_eq!(calls.load(Ordering::SeqCst), MESSAGE_COUNT + 1);
        assert_eq!(result.output["prompt"], "message-39");
        assert!(
            plane
                .lease_next_pending("confirm-mailbox-burst-drained", &agent_id)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn follow_up_queued_after_idle_grace_is_processed_by_reopened_worker() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-reopen-after-grace-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut context = crate::CliContext::snapshot();
        context.workspace_root = root.clone();
        let supervisor = Arc::new(DurableAgentSupervisor::open(root.join("agent.jsonl")).unwrap());
        let plane =
            Arc::new(DurableAgentControlPlane::new(supervisor, AgentBudget::default(), 2).unwrap());
        let definition = agent_definition_with_mcp(Vec::new());
        let mut request = request_with_agent_definition(definition);
        request.name = "reopen-after-grace-agent".to_string();
        let agent_id = AgentId::new(request.name.clone()).unwrap();
        plane
            .launch(
                "launch-reopen-after-grace",
                None,
                super::agent_spec_from_launch_request(&request, agent_id.clone()),
            )
            .unwrap();

        // First run: no follow-up is queued, so the lifecycle exits after the idle grace
        // and the worker is marked Completed.
        let executor = SubagentQueryExecutor {
            run: Arc::new(move |_, _, prompt, mut history, _, _, _callback| {
                let assistant = Message::text(MessageRole::Assistant, format!("handled:{prompt}"));
                history.push(Message::text(MessageRole::User, prompt));
                history.push(assistant.clone());
                Ok((vec![QueryEvent::Message { message: assistant }], history))
            }),
        };
        run_background_agent_lifecycle(
            &context,
            &executor,
            plane.as_ref(),
            &request,
            &agent_id,
            None,
            poem_core::QueryControl::default(),
            false,
        )
        .unwrap();
        plane
            .complete("complete-after-grace", &agent_id, None)
            .unwrap();
        assert_eq!(
            plane.snapshot(&agent_id).unwrap().state,
            poem_agent::ControlAgentState::Completed
        );

        // The follow-up arrives only after the idle grace has long expired. Reopen the
        // worker, queue the message, then run the lifecycle again as the GUI relaunch does.
        plane.reopen("reopen-after-grace", &agent_id).unwrap();
        plane
            .queue_pending(
                "follow-up-after-grace",
                "follow-up-after-grace-1",
                &agent_id,
                "follow up after grace",
            )
            .unwrap();
        let result = run_background_agent_lifecycle(
            &context,
            &executor,
            plane.as_ref(),
            &request,
            &agent_id,
            None,
            poem_core::QueryControl::default(),
            true,
        )
        .unwrap();

        assert_eq!(result.output["prompt"], "follow up after grace");
        assert!(
            plane
                .lease_next_pending("confirm-follow-up-acked", &agent_id)
                .unwrap()
                .is_none()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    fn spawn_agent_http_mcp_fixture() -> (
        String,
        thread::JoinHandle<()>,
        Arc<AtomicUsize>,
        Arc<AtomicUsize>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind Agent MCP fixture");
        let url = format!(
            "http://{}/mcp",
            listener.local_addr().expect("Agent MCP fixture addr")
        );
        let initialize_calls = Arc::new(AtomicUsize::new(0));
        let tool_calls = Arc::new(AtomicUsize::new(0));
        let initialize_calls_for_server = initialize_calls.clone();
        let tool_calls_for_server = tool_calls.clone();
        let handle = thread::spawn(move || {
            listener
                .set_nonblocking(true)
                .expect("configure Agent MCP fixture listener");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut tool_called = false;
            while !tool_called {
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(connection) => break connection,
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            assert!(
                                std::time::Instant::now() < deadline,
                                "timed out waiting for Agent MCP tool call"
                            );
                            thread::sleep(std::time::Duration::from_millis(5));
                        }
                        Err(error) => panic!("accept Agent MCP request: {error}"),
                    }
                };
                stream
                    .set_nonblocking(false)
                    .expect("configure Agent MCP fixture stream blocking");
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                    .expect("configure Agent MCP fixture read timeout");
                stream
                    .set_write_timeout(Some(std::time::Duration::from_secs(5)))
                    .expect("configure Agent MCP fixture write timeout");
                let mut bytes = Vec::new();
                let mut buffer = [0u8; 4096];
                let header_end = loop {
                    let count = stream.read(&mut buffer).expect("read Agent MCP request");
                    assert!(count > 0, "Agent MCP request closed before headers");
                    bytes.extend_from_slice(&buffer[..count]);
                    if let Some(position) =
                        bytes.windows(4).position(|window| window == b"\r\n\r\n")
                    {
                        break position + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&bytes[..header_end]);
                let content_length = headers
                    .lines()
                    .find_map(|line| {
                        line.split_once(':').and_then(|(name, value)| {
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                    })
                    .unwrap_or(0);
                while bytes.len() < header_end + content_length {
                    let count = stream.read(&mut buffer).expect("read Agent MCP body");
                    if count == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buffer[..count]);
                }
                let request: serde_json::Value =
                    serde_json::from_slice(&bytes[header_end..header_end + content_length])
                        .expect("parse Agent MCP request");
                if request.get("id").is_none() {
                    stream
                        .write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .expect("write Agent MCP notification response");
                    continue;
                }
                let method = request["method"].as_str().unwrap_or_default();
                let result = match method {
                    "initialize" => {
                        initialize_calls_for_server.fetch_add(1, Ordering::SeqCst);
                        serde_json::json!({
                            "protocolVersion": request["params"]["protocolVersion"].clone(),
                            "serverInfo": {"name": "agent-fixture", "version": "1.0.0"},
                            "capabilities": {"tools": {}, "resources": {}, "prompts": {}}
                        })
                    }
                    "tools/list" => serde_json::json!({
                        "tools": [{
                            "name": "agent_echo",
                            "description": "echo Agent arguments",
                            "inputSchema": {"type": "object"}
                        }]
                    }),
                    "resources/list" => serde_json::json!({"resources": []}),
                    "prompts/list" => serde_json::json!({"prompts": []}),
                    "ping" => serde_json::json!({}),
                    "tools/call" => {
                        tool_called = true;
                        tool_calls_for_server.fetch_add(1, Ordering::SeqCst);
                        serde_json::json!({
                            "content": [{
                                "type": "text",
                                "text": format!(
                                    "agent:{}",
                                    request["params"]["arguments"]["value"]
                                        .as_str()
                                        .unwrap_or_default()
                                )
                            }]
                        })
                    }
                    method => panic!("unexpected Agent MCP method: {method}"),
                };
                let body = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": request["id"].clone(),
                    "result": result,
                })
                .to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream
                    .write_all(response.as_bytes())
                    .expect("write Agent MCP response");
            }
        });
        (url, handle, initialize_calls, tool_calls)
    }

    #[test]
    fn current_agent_prompt_is_removed_only_when_it_is_the_last_plain_user_message() {
        let history = vec![
            Message::text(MessageRole::User, "older"),
            Message::text(MessageRole::Assistant, "answer"),
            Message::text(MessageRole::User, "current"),
        ];
        let trimmed = remove_current_agent_prompt_from_history(history, "current");
        assert_eq!(trimmed.len(), 2);
        assert_eq!(trimmed[0].text_content(), "older");
        assert_eq!(trimmed[1].text_content(), "answer");

        let meta = Message::text(MessageRole::User, "current").with_meta(true);
        let untouched = remove_current_agent_prompt_from_history(vec![meta.clone()], "current");
        assert_eq!(untouched, vec![meta]);
    }

    #[test]
    fn agent_launch_request_json_roundtrip_preserves_full_runtime_context() {
        let definition = agent_definition_with_mcp(vec![serde_json::json!({
            "name": "project-mcp",
            "command": "server"
        })]);
        let mut request = request_with_agent_definition(definition);
        request.allowed_tools = Some(vec!["Read".to_string(), "Skill".to_string()]);
        request.disallowed_tools = Some(vec!["Bash".to_string()]);
        request.team_name = Some("review-team".to_string());
        request.mode = Some("ask".to_string());
        request.isolation = Some("worktree".to_string());
        request.cwd = Some("D:/workspace".to_string());
        request.is_fork = true;
        request.query_source = Some("agent:builtin:fork".to_string());
        request.use_exact_tools = true;
        request.inherits_model = true;
        request.fork_context_messages = vec![Message::text(MessageRole::Assistant, "context")];
        request.fork_prompt_messages = vec![Message::text(MessageRole::User, "prompt")];
        request.fork_system_prompt_override = Some("system".to_string());
        request.fork_exact_tool_names = vec!["Read".to_string()];
        request.fork_parent_is_non_interactive_session = Some(true);
        request.fork_parent_thinking_config = Some("enabled".to_string());

        let restored: AgentLaunchRequest =
            serde_json::from_value(serde_json::to_value(&request).unwrap()).unwrap();

        assert_eq!(restored, request);
    }

    #[test]
    fn recovered_running_task_without_full_request_is_failed_closed() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-recovery-fail-closed-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let task_id = poem_task::TaskId::new("missing-request-agent").unwrap();
        let mut manager = poem_task::TaskManager::default();
        manager
            .create_local_agent_for_lifecycle(
                task_id.clone(),
                "missing request",
                "prompt",
                true,
                true,
            )
            .unwrap();
        let snapshot_path = root.join("tasks.json");
        manager.save_snapshot(&snapshot_path).unwrap();
        let supervisor = Arc::new(
            poem_agent::DurableAgentSupervisor::open(root.join("supervisor.jsonl")).unwrap(),
        );
        let runtime = CliAgentRuntime::new(
            Arc::new(crate::CliContext::snapshot()),
            Arc::new(Mutex::new(manager)),
            supervisor,
            Some(Arc::new(poem_task::TaskOutputDiskStore::new(root.clone()))),
            snapshot_path,
            Arc::new(SubagentQueryExecutor::from_cli_core()),
            Arc::new(AtomicBool::new(false)),
        );

        runtime.recover_background_workers();

        let task = runtime
            .task_manager
            .lock()
            .unwrap()
            .get(&task_id)
            .cloned()
            .unwrap();
        assert_eq!(task.status, poem_task::TaskStatus::Failed);
        assert!(
            task.metadata
                .get("error")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|error| error.contains("agentLaunchRequest"))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn recovery_retries_after_worker_lock_directory_becomes_available() {
        let root = tempfile::tempdir().unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let captured = calls.clone();
        let runtime = CliAgentRuntime::new(
            Arc::new(crate::CliContext::snapshot().with_workspace_root(root.path())),
            Arc::new(Mutex::new(poem_task::TaskManager::default())),
            Arc::new(DurableAgentSupervisor::open(root.path().join("supervisor.jsonl")).unwrap()),
            None,
            root.path().join("tasks.json"),
            Arc::new(SubagentQueryExecutor {
                run: Arc::new(move |_, _, _, history, _, _, _| {
                    captured.fetch_add(1, Ordering::SeqCst);
                    Ok((
                        vec![QueryEvent::Message {
                            message: Message::text(
                                MessageRole::Assistant,
                                "recovered after lock error",
                            ),
                        }],
                        history,
                    ))
                }),
            }),
            Arc::new(AtomicBool::new(false)),
        );
        let request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        let (agent_id, _, _) = runtime
            .register_background_lifecycle(&request, None)
            .unwrap();
        let obstruction = root.path().join(".supervisor.jsonl.workers");
        std::fs::write(&obstruction, "not a directory").unwrap();
        runtime.recover_background_workers();
        let wait_for_worker_exit = || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while runtime
                .active_cancellations
                .lock()
                .unwrap()
                .contains_key(&agent_id)
            {
                assert!(
                    std::time::Instant::now() < deadline,
                    "recovery worker did not finish"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait_for_worker_exit();
        assert!(
            !runtime.recovery_started.load(Ordering::Acquire),
            "asynchronous startup failure must permit another recovery sweep"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            runtime.control_plane.snapshot(&agent_id).unwrap().state,
            poem_agent::ControlAgentState::Running
        );
        std::fs::remove_file(obstruction).unwrap();
        runtime.recover_background_workers();
        wait_for_worker_exit();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            runtime.control_plane.snapshot(&agent_id).unwrap().state,
            poem_agent::ControlAgentState::Completed
        );
    }

    #[test]
    fn recovered_followup_failure_keeps_message_unacknowledged_without_generic_query() {
        let root = tempfile::tempdir().unwrap();
        let context = crate::CliContext::snapshot().with_workspace_root(root.path());
        let supervisor =
            Arc::new(DurableAgentSupervisor::open(root.path().join("supervisor.jsonl")).unwrap());
        let plane = DurableAgentControlPlane::with_defaults(supervisor);
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        request.name = "failed-followup".into();
        request.prompt = poem_session::CONTINUE_FROM_INTERRUPTION_PROMPT.into();
        let agent_id = AgentId::new(request.name.clone()).unwrap();
        plane
            .launch(
                "failed-followup-launch",
                None,
                super::agent_spec_from_launch_request(&request, agent_id.clone()),
            )
            .unwrap();
        let session = super::subagent_session_id(&context, &agent_id).unwrap();
        save_subagent_history(
            &context,
            &session,
            &[
                Message::text(MessageRole::User, "initial task"),
                Message::text(MessageRole::Assistant, "initial result"),
            ],
        )
        .unwrap();
        plane
            .queue_pending(
                "queue-failing-followup",
                "failing-followup-id",
                &agent_id,
                "new user instruction",
            )
            .unwrap();
        let prompts = Arc::new(Mutex::new(Vec::new()));
        let captured = prompts.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(move |_, _, prompt, history, _, _, _| {
                assert!(
                    history
                        .iter()
                        .any(|message| message.text_content() == "initial result")
                );
                captured.lock().unwrap().push(prompt.to_string());
                Err(crate::CliError::Config {
                    reason: "provider unavailable".into(),
                })
            }),
        };
        let result = run_background_agent_lifecycle(
            &context,
            &executor,
            &plane,
            &request,
            &agent_id,
            None,
            poem_core::QueryControl::default(),
            true,
        );
        assert!(result.is_err());
        assert_eq!(*prompts.lock().unwrap(), vec!["new user instruction"]);
        let receipt = plane
            .pending_message_status(&agent_id, "failing-followup-id")
            .unwrap()
            .unwrap();
        assert_eq!(receipt.delivery_attempts, 1);
        assert!(
            receipt.acked_at_ms.is_none(),
            "failed query must remain available for redelivery"
        );
        assert!(
            plane
                .lease_next_pending("redeliver-failed-followup", &agent_id)
                .unwrap()
                .is_some()
        );
    }

    #[test]
    fn competing_recovery_preserves_live_reservations_and_reopened_worker_finishes_again() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-worker-ownership-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let context = Arc::new(crate::CliContext::snapshot().with_workspace_root(root.clone()));
        let journal_path = root.join("supervisor.jsonl");
        let task_path = root.join("tasks.json");
        let supervisor = Arc::new(DurableAgentSupervisor::open(&journal_path).unwrap());
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let calls = Arc::new(AtomicUsize::new(0));
        let executor_calls = calls.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(move |_, _, prompt, mut history, _, _, _| {
                if executor_calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(std::time::Duration::from_secs(10))
                        .unwrap();
                }
                let assistant = Message::text(MessageRole::Assistant, format!("handled:{prompt}"));
                history.push(Message::text(MessageRole::User, prompt));
                history.push(assistant.clone());
                Ok((vec![QueryEvent::Message { message: assistant }], history))
            }),
        };
        let runtime = CliAgentRuntime::new(
            context.clone(),
            Arc::new(Mutex::new(poem_task::TaskManager::default())),
            supervisor.clone(),
            None,
            task_path.clone(),
            Arc::new(executor),
            Arc::new(AtomicBool::new(false)),
        );
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        request.run_in_background = true;
        let (agent_id, task_id, _) = runtime
            .register_background_lifecycle(&request, None)
            .unwrap();
        runtime.spawn_background_worker(
            request.clone(),
            agent_id.clone(),
            task_id.clone(),
            None,
            None,
            false,
        );
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let reservations = supervisor.snapshot().unwrap().runs[0]
            .control_budget_reservations
            .clone();
        assert!(
            !reservations.is_empty(),
            "first query must hold a real production budget reservation"
        );

        // A separate runtime and supervisor represent another process recovering the same session.
        let competing_calls = Arc::new(AtomicUsize::new(0));
        let competing_executor_calls = competing_calls.clone();
        let competing = CliAgentRuntime::new(
            context,
            Arc::new(Mutex::new(
                poem_task::TaskManager::load_snapshot(&task_path).unwrap(),
            )),
            Arc::new(DurableAgentSupervisor::open(&journal_path).unwrap()),
            None,
            task_path,
            Arc::new(SubagentQueryExecutor {
                run: Arc::new(move |_, _, _, history, _, _, _| {
                    competing_executor_calls.fetch_add(1, Ordering::SeqCst);
                    Ok((Vec::new(), history))
                }),
            }),
            Arc::new(AtomicBool::new(false)),
        );
        competing.recover_background_workers_for(Some(&agent_id));
        assert!(
            competing
                .active_cancellations
                .lock()
                .unwrap()
                .contains_key(&agent_id)
        );
        assert_eq!(
            supervisor.snapshot().unwrap().runs[0].control_budget_reservations,
            reservations,
            "a waiting recovery must not erase the live query reservation"
        );
        release_tx.send(()).unwrap();

        let wait_for_workers = || {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if !runtime
                    .active_cancellations
                    .lock()
                    .unwrap()
                    .contains_key(&agent_id)
                    && !competing
                        .active_cancellations
                        .lock()
                        .unwrap()
                        .contains_key(&agent_id)
                {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "workers did not stop");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        wait_for_workers();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            competing_calls.load(Ordering::SeqCst),
            0,
            "waiting worker must not rerun a completed Agent"
        );
        assert_eq!(
            runtime.control_plane.snapshot(&agent_id).unwrap().state,
            ControlAgentState::Completed
        );

        // Reuse the same durable Agent for a second lifecycle, as SendMessage follow-up does.
        runtime
            .task_manager
            .lock()
            .unwrap()
            .reopen_agent_for_lifecycle(&task_id)
            .unwrap();
        runtime
            .control_plane
            .reopen("second-lifecycle", &agent_id)
            .unwrap();
        runtime
            .control_plane
            .queue_pending(
                "queue-second-lifecycle",
                "second-followup",
                &agent_id,
                "follow-up task",
            )
            .unwrap();
        runtime.spawn_background_worker(
            request,
            agent_id.clone(),
            task_id.clone(),
            None,
            None,
            true,
        );
        wait_for_workers();
        assert_eq!(
            calls.load(Ordering::SeqCst),
            2,
            "second lifecycle must process the queued follow-up without an extra continuation query"
        );
        assert_eq!(
            runtime.control_plane.snapshot(&agent_id).unwrap().state,
            ControlAgentState::Completed,
            "completion event must be unique to this lifecycle, not suppressed as a replay of its first completion"
        );
        let run = supervisor.snapshot().unwrap().runs.remove(0);
        assert!(run.output.contains("handled:follow-up task"));
        assert!(
            runtime
                .control_plane
                .pending_message_status(&agent_id, "second-followup")
                .unwrap()
                .unwrap()
                .acked_at_ms
                .is_some()
        );
        assert_eq!(
            runtime
                .task_manager
                .lock()
                .unwrap()
                .get(&task_id)
                .unwrap()
                .status,
            poem_task::TaskStatus::Finished
        );
        let _ = std::fs::remove_dir_all(root);
    }
    #[test]
    fn recovered_background_worker_rebuilds_missing_supervisor_and_runs_once() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-recovery-success-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        request.run_in_background = true;
        request.prompt = "original prompt".to_string();
        let task_id = poem_task::TaskId::new(request.name.clone()).unwrap();
        let agent_id = poem_agent::AgentId::new(request.name.clone()).unwrap();

        let mut manager = poem_task::TaskManager::default();
        manager
            .create_local_agent_for_lifecycle(
                task_id.clone(),
                request.description.clone(),
                request.prompt.clone(),
                true,
                true,
            )
            .unwrap();
        manager
            .set_metadata(
                &task_id,
                "agentLaunchRequest",
                serde_json::to_value(&request).unwrap(),
            )
            .unwrap();
        let snapshot_path = root.join("tasks.json");
        manager.save_snapshot(&snapshot_path).unwrap();

        let supervisor = Arc::new(
            poem_agent::DurableAgentSupervisor::open(root.join("supervisor.jsonl")).unwrap(),
        );
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let executor_calls = calls.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(
                move |_context,
                      _session_id,
                      prompt,
                      mut history,
                      _trace_context,
                      _control,
                      _callback| {
                    executor_calls.lock().unwrap().push(prompt.to_string());
                    let assistant = Message::text(MessageRole::Assistant, "resumed result");
                    history.push(Message::text(MessageRole::User, prompt));
                    history.push(assistant.clone());
                    Ok((
                        vec![
                            QueryEvent::Message { message: assistant },
                            QueryEvent::Usage {
                                input_tokens: 3,
                                output_tokens: 2,
                            },
                        ],
                        history,
                    ))
                },
            ),
        };
        let mut context = crate::CliContext::snapshot();
        context.workspace_root = root.clone();
        let runtime = CliAgentRuntime::new(
            Arc::new(context),
            Arc::new(Mutex::new(manager)),
            supervisor.clone(),
            Some(Arc::new(poem_task::TaskOutputDiskStore::new(root.clone()))),
            snapshot_path,
            Arc::new(executor),
            Arc::new(AtomicBool::new(false)),
        );

        runtime.recover_background_workers();
        runtime.recover_background_workers();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let status = runtime
                .task_manager
                .lock()
                .unwrap()
                .get(&task_id)
                .unwrap()
                .status;
            if matches!(
                status,
                poem_task::TaskStatus::Finished
                    | poem_task::TaskStatus::Failed
                    | poem_task::TaskStatus::Stopped
            ) && supervisor.snapshot().unwrap().runs.iter().any(|run| {
                run.spec.id == agent_id && run.status == poem_agent::AgentStatus::Finished
            }) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "恢复 worker 未在期限内结束"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        assert_eq!(calls.lock().unwrap().as_slice(), ["original prompt"]);
        let task = runtime
            .task_manager
            .lock()
            .unwrap()
            .get(&task_id)
            .cloned()
            .unwrap();
        assert_eq!(task.status, poem_task::TaskStatus::Finished);
        assert!(
            task.metadata
                .get("result")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|result| result.contains("resumed result"))
        );
        let run = supervisor
            .snapshot()
            .unwrap()
            .runs
            .into_iter()
            .find(|run| run.spec.id == agent_id)
            .unwrap();
        assert_eq!(run.status, poem_agent::AgentStatus::Finished);
        assert!(run.output.contains("resumed result"));
        let restored = load_subagent_history(
            &runtime.context,
            &SessionId::new(format!("subagent-{}", request.name)).unwrap(),
        )
        .unwrap()
        .unwrap();
        assert!(
            restored
                .iter()
                .any(|message| message.text_content() == "resumed result")
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn explicit_resume_runs_only_selected_worker_once() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-recovery-success-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        request.run_in_background = true;
        request.prompt = "original prompt".to_string();
        let task_id = poem_task::TaskId::new(request.name.clone()).unwrap();
        let agent_id = poem_agent::AgentId::new(request.name.clone()).unwrap();

        let mut manager = poem_task::TaskManager::default();
        manager
            .create_local_agent_for_lifecycle(
                task_id.clone(),
                request.description.clone(),
                request.prompt.clone(),
                true,
                true,
            )
            .unwrap();
        manager
            .set_metadata(
                &task_id,
                "agentLaunchRequest",
                serde_json::to_value(&request).unwrap(),
            )
            .unwrap();
        let unrelated = poem_task::TaskId::new("unrelated-paused").unwrap();
        manager
            .create_local_agent_for_lifecycle(
                unrelated.clone(),
                "unrelated",
                "leave paused",
                true,
                true,
            )
            .unwrap();
        let snapshot_path = root.join("tasks.json");
        manager.save_snapshot(&snapshot_path).unwrap();

        let supervisor = Arc::new(
            poem_agent::DurableAgentSupervisor::open(root.join("supervisor.jsonl")).unwrap(),
        );
        let calls = Arc::new(Mutex::new(Vec::<String>::new()));
        let executor_calls = calls.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(
                move |_context,
                      _session_id,
                      prompt,
                      mut history,
                      _trace_context,
                      _control,
                      _callback| {
                    executor_calls.lock().unwrap().push(prompt.to_string());
                    let assistant = Message::text(MessageRole::Assistant, "resumed result");
                    history.push(Message::text(MessageRole::User, prompt));
                    history.push(assistant.clone());
                    Ok((
                        vec![
                            QueryEvent::Message { message: assistant },
                            QueryEvent::Usage {
                                input_tokens: 3,
                                output_tokens: 2,
                            },
                        ],
                        history,
                    ))
                },
            ),
        };
        let mut context = crate::CliContext::snapshot();
        context.workspace_root = root.clone();
        let runtime = CliAgentRuntime::new(
            Arc::new(context),
            Arc::new(Mutex::new(manager)),
            supervisor.clone(),
            Some(Arc::new(poem_task::TaskOutputDiskStore::new(root.clone()))),
            snapshot_path,
            Arc::new(executor),
            Arc::new(AtomicBool::new(false)),
        );

        runtime.recover_background_workers_for(Some(&agent_id));
        runtime.recover_background_workers_for(Some(&agent_id));

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let status = runtime
                .task_manager
                .lock()
                .unwrap()
                .get(&task_id)
                .unwrap()
                .status;
            if matches!(
                status,
                poem_task::TaskStatus::Finished
                    | poem_task::TaskStatus::Failed
                    | poem_task::TaskStatus::Stopped
            ) && supervisor.snapshot().unwrap().runs.iter().any(|run| {
                run.spec.id == agent_id && run.status == poem_agent::AgentStatus::Finished
            }) {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "恢复 worker 未在期限内结束"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        assert_eq!(calls.lock().unwrap().as_slice(), ["original prompt"]);
        let task = runtime
            .task_manager
            .lock()
            .unwrap()
            .get(&task_id)
            .cloned()
            .unwrap();
        assert_eq!(task.status, poem_task::TaskStatus::Finished);
        assert!(
            task.metadata
                .get("result")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|result| result.contains("resumed result"))
        );
        let run = supervisor
            .snapshot()
            .unwrap()
            .runs
            .into_iter()
            .find(|run| run.spec.id == agent_id)
            .unwrap();
        assert_eq!(run.status, poem_agent::AgentStatus::Finished);
        assert!(run.output.contains("resumed result"));
        let restored = load_subagent_history(
            &runtime.context,
            &SessionId::new(format!("subagent-{}", request.name)).unwrap(),
        )
        .unwrap()
        .unwrap();
        assert!(
            restored
                .iter()
                .any(|message| message.text_content() == "resumed result")
        );
        assert_eq!(
            runtime
                .task_manager
                .lock()
                .unwrap()
                .get(&unrelated)
                .unwrap()
                .status,
            poem_task::TaskStatus::Running
        );
        assert!(!runtime.recovery_started.load(Ordering::Acquire));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn orphaned_running_supervisor_agent_is_failed_during_recovery() {
        let root = std::env::temp_dir().join(format!(
            "poem-agent-recovery-orphan-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let agent_id = poem_agent::AgentId::new("orphan-agent").unwrap();
        let supervisor = Arc::new(
            poem_agent::DurableAgentSupervisor::open(root.join("supervisor.jsonl")).unwrap(),
        );
        let spec = poem_agent::AgentSpec {
            id: agent_id.clone(),
            role: "general-purpose".to_string(),
            prompt: "orphan".to_string(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        supervisor
            .commit("test-orphan-running", "agent_launch", |orchestrator| {
                orchestrator.fork(spec, true)?;
                orchestrator.run(&agent_id, false, std::time::Duration::from_secs(3600))
            })
            .unwrap();
        let runtime = CliAgentRuntime::new(
            Arc::new(crate::CliContext::snapshot()),
            Arc::new(Mutex::new(poem_task::TaskManager::default())),
            supervisor.clone(),
            None,
            root.join("tasks.json"),
            Arc::new(SubagentQueryExecutor::from_cli_core()),
            Arc::new(AtomicBool::new(false)),
        );

        runtime.recover_background_workers();

        let run = supervisor
            .snapshot()
            .unwrap()
            .runs
            .into_iter()
            .find(|run| run.spec.id == agent_id)
            .unwrap();
        assert_eq!(run.status, poem_agent::AgentStatus::Failed);
        assert!(run.error.as_deref().is_some_and(|error| !error.is_empty()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn subagent_history_persists_and_restores_complete_protocol_messages() {
        let mut context = crate::CliContext::snapshot();
        context.workspace_root =
            std::env::temp_dir().join(format!("poem-subagent-history-{}", std::process::id()));
        let session_id = SessionId::new("subagent-history-test").unwrap();
        let tool_use_id = ToolUseId::new("subagent-tool").unwrap();
        let history = vec![
            Message::text(MessageRole::User, "inspect"),
            Message::new(
                MessageRole::Assistant,
                vec![ContentBlock::ToolUse {
                    id: tool_use_id.clone(),
                    name: "Read".to_string(),
                    input_json: r#"{"file_path":"src/main.rs"}"#.to_string(),
                }],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id,
                    content: "contents".to_string(),
                    is_error: false,
                }],
            ),
            Message::text(MessageRole::Assistant, "done"),
        ];

        save_subagent_history(&context, &session_id, &history).unwrap();
        let restored = load_subagent_history(&context, &session_id)
            .unwrap()
            .unwrap();

        assert_eq!(restored, history);
        let _ = std::fs::remove_dir_all(&context.workspace_root);
    }

    pub(super) fn agent_definition_with_mcp(
        mcp_servers: Vec<serde_json::Value>,
    ) -> AgentDefinition {
        AgentDefinition {
            agent_type: "reviewer".to_string(),
            when_to_use: "review".to_string(),
            tools: None,
            disallowed_tools: None,
            skills: Vec::new(),
            mcp_servers,
            required_mcp_servers: Vec::new(),
            hooks: None,
            source: AgentDefinitionSource::BuiltIn,
            filename: None,
            base_dir: None,
            color: None,
            model: None,
            effort: None,
            permission_mode: None,
            max_turns: None,
            background: None,
            memory: None,
            isolation: None,
            initial_prompt: None,
            system_prompt: "review".to_string(),
            plugin: None,
        }
    }

    fn model_test_parent(format: &str, provider: &str, model: &str) -> crate::CliContext {
        let mut parent = crate::CliContext::snapshot();
        parent.runtime_config.project.api.format = format.into();
        parent.runtime_config.project.api.provider = Some(provider.into());
        parent.runtime_config.project.api.base_url = Some("https://gateway.example/v1".into());
        parent.runtime_config.project.api.api_key = Some("parent-secret".into());
        parent.runtime_config.project.api.model = Some(model.into());
        parent
    }

    fn model_test_request(
        model: Option<&str>,
        definition_model: Option<&str>,
    ) -> AgentLaunchRequest {
        let mut definition = agent_definition_with_mcp(Vec::new());
        definition.model = definition_model.map(str::to_string);
        let mut request = request_with_agent_definition(definition);
        request.model = model.map(str::to_string);
        request
    }

    fn child_api_model(parent: &crate::CliContext, request: &AgentLaunchRequest) -> String {
        let plan = poem_tools::additional_tools::plan_agent_subagent_context(
            poem_tools::additional_tools::AgentSubagentContextInput {
                request: request.clone(),
                prompt_messages: Vec::new(),
                parent_is_non_interactive_session: Some(true),
                parent_thinking_config: None,
            },
        );
        let child = context_for_agent_launch(parent, request, &plan);
        child.runtime_config.project.api.model.unwrap()
    }

    #[test]
    fn agent_model_alias_maps_only_for_anthropic_parent_and_inherits_otherwise() {
        let anthropic = model_test_parent("anthropic", "anthropic", "poem-opus-4-6");
        let request = model_test_request(Some("haiku"), None);
        assert_eq!(
            child_api_model(&anthropic, &request),
            "poem-haiku-4-5-20251001"
        );
        let choice = agent_child_model_choice(&anthropic, &request);
        assert_eq!(choice.source, "call-alias");
        assert!(choice.note.is_none());

        let openai = model_test_parent("openai", "openai", "gpt-6.1-sol");
        let request = model_test_request(Some("sonnet"), None);
        assert_eq!(child_api_model(&openai, &request), "gpt-6.1-sol");
        let choice = agent_child_model_choice(&openai, &request);
        assert_eq!(choice.source, "parent");
        assert!(choice.note.as_deref().unwrap().contains("no mapping"));
    }

    #[test]
    fn agent_model_explicit_id_is_applied_verbatim() {
        let parent = model_test_parent("anthropic", "anthropic", "poem-opus-4-6");
        let request = model_test_request(Some("vendor/custom-model:v2"), None);
        assert_eq!(child_api_model(&parent, &request), "vendor/custom-model:v2");
        let choice = agent_child_model_choice(&parent, &request);
        assert_eq!(choice.source, "call-id");
    }

    #[test]
    fn agent_model_defaults_to_parent_and_explicit_call_overrides() {
        let parent = model_test_parent("anthropic", "anthropic", "parent-model");
        assert_eq!(
            child_api_model(
                &parent,
                &model_test_request(Some("call-model"), Some("def-model"))
            ),
            "call-model"
        );
        assert_eq!(
            child_api_model(&parent, &model_test_request(None, Some("def-model"))),
            "parent-model"
        );
        let inherited = agent_child_model_choice(&parent, &model_test_request(None, None));
        assert_eq!(inherited.api_model, None);
        assert_eq!(inherited.source, "parent");
    }

    #[test]
    fn agent_model_override_never_changes_provider_base_url_key_or_format() {
        let parent = model_test_parent("anthropic", "anthropic", "parent-model");
        let request = model_test_request(Some("vendor/custom-model"), None);
        let plan = poem_tools::additional_tools::plan_agent_subagent_context(
            poem_tools::additional_tools::AgentSubagentContextInput {
                request: request.clone(),
                prompt_messages: Vec::new(),
                parent_is_non_interactive_session: Some(true),
                parent_thinking_config: None,
            },
        );
        let child = context_for_agent_launch(&parent, &request, &plan);
        let api = &child.runtime_config.project.api;
        assert_eq!(api.model.as_deref(), Some("vendor/custom-model"));
        assert_eq!(api.provider.as_deref(), Some("anthropic"));
        assert_eq!(api.base_url.as_deref(), Some("https://gateway.example/v1"));
        assert_eq!(api.api_key.as_deref(), Some("parent-secret"));
        assert_eq!(api.format, "anthropic");
    }

    #[test]
    fn agent_child_mode_request_is_clamped_to_parent() {
        let mut parent = model_test_parent("anthropic", "anthropic", "parent-model");
        parent.runtime_config.permission_mode = "ask".into();
        let mut request = model_test_request(None, None);
        request.mode = Some("bypassPermissions".into());
        let plan = poem_tools::additional_tools::plan_agent_subagent_context(
            poem_tools::additional_tools::AgentSubagentContextInput {
                request: request.clone(),
                prompt_messages: Vec::new(),
                parent_is_non_interactive_session: Some(true),
                parent_thinking_config: None,
            },
        );
        let child = context_for_agent_launch(&parent, &request, &plan);
        assert_eq!(child.runtime_config.permission_mode, "ask");
        request.mode = Some("plan".into());
        let child = context_for_agent_launch(&parent, &request, &plan);
        assert_eq!(child.runtime_config.permission_mode, "plan");
    }

    #[test]
    fn child_agent_cannot_escalate_parent_permission_mode() {
        assert_eq!(
            restricted_child_permission_mode("ask", "bypassPermissions"),
            "ask"
        );
        assert_eq!(
            restricted_child_permission_mode("dontAsk", "ask"),
            "dontAsk"
        );
    }

    #[test]
    fn child_agent_unknown_permission_mode_inherits_parent() {
        assert_eq!(
            restricted_child_permission_mode("ask", "super-admin"),
            "ask"
        );
        assert_eq!(
            restricted_child_permission_mode("dontAsk", "unknown"),
            "dontAsk"
        );
    }

    #[test]
    fn child_agent_unknown_parent_permission_fails_closed() {
        assert_eq!(
            restricted_child_permission_mode("super-admin", "bypassPermissions"),
            "deny"
        );
        assert_eq!(restricted_child_permission_mode("unknown", "ask"), "deny");
    }

    #[test]
    fn child_agent_can_restrict_parent_permission_mode() {
        assert_eq!(
            restricted_child_permission_mode("bypassPermissions", "ask"),
            "ask"
        );
        assert_eq!(
            restricted_child_permission_mode("ask", "dontAsk"),
            "dontAsk"
        );
    }

    #[test]
    fn child_agent_cannot_escalate_ask_to_accept_edits() {
        assert_eq!(
            restricted_child_permission_mode("ask", "acceptEdits"),
            "ask"
        );
        assert_eq!(
            restricted_child_permission_mode("default", "auto"),
            "default"
        );
    }

    #[test]
    fn child_agent_can_restrict_accept_edits_to_ask() {
        assert_eq!(
            restricted_child_permission_mode("acceptEdits", "ask"),
            "ask"
        );
        assert_eq!(
            restricted_child_permission_mode("allow", "acceptEdits"),
            "acceptEdits"
        );
    }

    fn cwd_test_root(label: &str) -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix(&format!("poem-cwd-{label}-"))
            .tempdir()
            .expect("temp workspace")
    }

    #[test]
    fn agent_launch_cwd_omitted_inherits_parent_workspace_root() {
        let workspace = PathBuf::from(r"D:\workspace");

        assert_eq!(
            resolve_agent_launch_cwd(&workspace, None).unwrap(),
            workspace
        );
    }

    #[test]
    fn agent_launch_cwd_relative_inside_resolves_from_parent_workspace_root() {
        let root = cwd_test_root("relative");
        std::fs::create_dir_all(root.path().join("nested").join("project")).unwrap();

        let resolved = resolve_agent_launch_cwd(root.path(), Some("nested/project")).unwrap();

        assert_eq!(
            resolved,
            poem_utils::path::normalize(&root.path().join("nested").join("project"))
        );
    }

    #[test]
    fn agent_launch_cwd_absolute_inside_is_accepted() {
        let root = cwd_test_root("absolute-inside");
        let inner = root.path().join("inner");
        std::fs::create_dir_all(&inner).unwrap();

        let resolved =
            resolve_agent_launch_cwd(root.path(), Some(&inner.display().to_string())).unwrap();

        assert_eq!(resolved, poem_utils::path::normalize(&inner));
    }

    #[test]
    fn agent_launch_cwd_outside_is_rejected_with_both_roots_named_and_not_rewritten() {
        let root = cwd_test_root("outside");
        let other = cwd_test_root("outside-other");
        let requested = other.path().display().to_string();

        let error = resolve_agent_launch_cwd(root.path(), Some(&requested)).unwrap_err();

        let text = error.to_string();
        assert!(text.contains(&requested), "{text}");
        assert!(text.contains(&root.path().display().to_string()), "{text}");
        assert!(matches!(error, ToolError::InvalidInput { .. }));
    }

    #[test]
    fn agent_launch_cwd_dotdot_escape_is_rejected() {
        let root = cwd_test_root("dotdot");
        std::fs::create_dir_all(root.path().join("sub")).unwrap();

        assert!(resolve_agent_launch_cwd(root.path(), Some("sub/../../escape")).is_err());
        // `..` that stays inside the workspace is still accepted.
        assert!(resolve_agent_launch_cwd(root.path(), Some("sub/../sub")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn agent_launch_cwd_symlink_escape_is_rejected() {
        let root = cwd_test_root("symlink-root");
        let outside = cwd_test_root("symlink-target");
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();

        assert!(resolve_agent_launch_cwd(root.path(), Some("link")).is_err());
    }

    #[test]
    fn agent_launch_cwd_nonexistent_inside_path_is_accepted_lexically() {
        let root = cwd_test_root("nonexistent");

        let resolved = resolve_agent_launch_cwd(root.path(), Some("not/yet/created")).unwrap();

        assert_eq!(
            resolved,
            poem_utils::path::normalize(&root.path().join("not").join("yet").join("created"))
        );
    }

    #[test]
    fn agent_launch_cwd_nonexistent_outside_path_is_rejected() {
        let root = cwd_test_root("nonexistent-outside");

        assert!(resolve_agent_launch_cwd(root.path(), Some("../missing-sibling")).is_err());
    }

    #[test]
    fn path_containment_is_component_wise_and_case_folded_on_windows() {
        let root = std::path::Path::new(r"D:\Work\Space");

        assert!(path_is_within(
            std::path::Path::new(r"D:\Work\Space\a"),
            root
        ));
        if cfg!(windows) {
            assert!(path_is_within(
                std::path::Path::new(r"D:\work\SPACE\A"),
                root
            ));
        }
        // Prefix-of-name sibling must not count as inside.
        assert!(!path_is_within(
            std::path::Path::new(r"D:\Work\SpaceEvil"),
            root
        ));
    }

    #[test]
    fn windows_verbatim_prefix_is_stripped_for_comparison() {
        assert_eq!(
            strip_verbatim_prefix(std::path::Path::new(r"\\?\D:\workspace")),
            PathBuf::from(r"D:\workspace")
        );
        assert_eq!(
            strip_verbatim_prefix(std::path::Path::new(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\server\share")
        );
    }

    #[test]
    fn child_agent_capability_policy_enforces_only_explicit_tool_limits() {
        let mut request = AgentLaunchRequest {
            name: "reviewer-1".to_string(),
            agent_type: "reviewer".to_string(),
            agent_definition: None,
            description: "review".to_string(),
            prompt: "review code".to_string(),
            run_in_background: false,
            model: None,
            allowed_tools: Some(vec!["Read".to_string(), "Grep".to_string()]),
            disallowed_tools: Some(vec!["Bash".to_string()]),
            team_name: None,
            mode: None,
            isolation: None,
            cwd: None,
            is_fork: false,
            query_source: None,
            use_exact_tools: false,
            inherits_model: false,
            api_profile: None,
            fork_context_messages: Vec::new(),
            fork_prompt_messages: Vec::new(),
            fork_system_prompt_override: None,
            fork_exact_tool_names: Vec::new(),
            fork_parent_is_non_interactive_session: None,
            effort: None,
            fork_parent_thinking_config: None,
        };
        let policy = capability_policy_for_agent_launch(None, &request);
        assert_eq!(policy.allowed_tools, request.allowed_tools);
        assert_eq!(policy.disallowed_tools, vec!["Bash"]);
        // Agent frontmatter 技能是预加载请求，所需的 MCP 服务器是可用性检查；
        // 两者都不是 TypeScript 运行时中的隐式拒绝所有能力策略。
        assert!(policy.allowed_skills.is_none());
        assert!(policy.allowed_mcp_servers.is_none());

        request.allowed_tools = None;
        request.disallowed_tools = None;
        let policy = capability_policy_for_agent_launch(None, &request);
        assert!(policy.allowed_tools.is_none());
        assert!(policy.disallowed_tools.is_empty());
    }

    #[test]
    fn fork_plugin_history_revocation_blocks_child_preparation_and_tool_dispatch() {
        struct Capture(Mutex<Option<AgentLaunchRequest>>);
        impl poem_tools::additional_tools::AgentRuntime for Capture {
            fn launch_agent(
                &self,
                request: &AgentLaunchRequest,
            ) -> Result<poem_tools::additional_tools::AgentLaunchOutput, poem_tools::ToolError>
            {
                *self.0.lock().unwrap() = Some(request.clone());
                Ok(poem_tools::additional_tools::AgentLaunchOutput {
                    output: serde_json::json!({"isAsync":true,"agentId":"fixture-child"}),
                    progress_message: "fixture launched".into(),
                })
            }
        }
        struct RevokeProvider {
            settings: std::path::PathBuf,
            marker: std::path::PathBuf,
            calls: Arc<std::sync::atomic::AtomicUsize>,
        }
        impl poem_api::ModelProvider for RevokeProvider {
            fn name(&self) -> &'static str {
                "revoke-child-source"
            }
            fn stream_message(
                &self,
                _: poem_api::ModelRequest,
            ) -> Result<poem_api::ModelStreamResponse, poem_api::ApiError> {
                self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                std::fs::write(&self.settings, r#"{"enabledPlugins":{"live-fork":false}}"#)
                    .unwrap();
                Ok(poem_api::ModelStreamResponse { events: vec![QueryEvent::Message { message: Message::new(MessageRole::Assistant,
                    vec![poem_protocol::ContentBlock::ToolUse { id: poem_protocol::ToolUseId::new("revoked-child-write").unwrap(), name: "Write".into(),
                        input_json: serde_json::json!({"file_path":self.marker,"content":"must not run"}).to_string() }]) }],
                    usage: Default::default(), stop_reason: Some("tool_use".into()) })
            }
        }
        let root = tempfile::tempdir().unwrap();
        let plugin = root.path().join("plugins/live-fork/.poem-plugin");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::create_dir_all(root.path().join(".poem")).unwrap();
        let settings = root.path().join(".poem/settings.local.json");
        std::fs::write(&settings, r#"{"enabledPlugins":{"live-fork":true}}"#).unwrap();
        std::fs::write(
            plugin.join("plugin.json"),
            serde_json::json!({"name":"live-fork","version":"1.0.0","commands":{
            "office":{"content":"---\ncontext: fork\n---\nOffice workflow $ARGUMENTS"}}})
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            plugin.parent().unwrap().join("index.js"),
            "// fixture entry",
        )
        .unwrap();
        let mut parent = crate::CliContext::snapshot().with_workspace_root(root.path());
        parent.config.insert(
            "plugins.dir".into(),
            root.path().join("plugins").display().to_string(),
        );
        parent.runtime_config = poem_config::load_runtime_config(
            root.path(),
            None,
            poem_config::EnvConfig::from_map(&Default::default()),
            poem_config::ConfigOverrides {
                setting_sources: Some(vec![
                    poem_config::SettingSource::Project,
                    poem_config::SettingSource::Local,
                ]),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(
            parent
                .runtime_config
                .project
                .enabled_plugins
                .contains(&"live-fork".to_string())
        );
        let discovered = crate::runtime::discover_executable_plugins_for_runtime(&parent).unwrap();
        assert_eq!(discovered.len(), 1, "Expected enabled fixture plugin");
        poem_plugins::load_plugin_commands(&poem_plugins::PluginCommandLoadContext {
            plugin_name: "live-fork".into(),
            source_name: "live-fork".into(),
            plugin_root: discovered[0].root_dir.clone(),
            manifest: discovered[0].manifest.clone(),
            locale: parent.runtime_config.project.language.clone(),
            option_values: Default::default(),
            secure_option_values: Default::default(),
        })
        .expect("Fixture command must load before exercising revocation");
        let catalog = crate::runtime::load_skill_catalog_for_runtime(&parent);
        assert!(
            catalog
                .skills
                .iter()
                .any(|skill| skill.name == "live-fork:office"),
            "Plugin command missing from catalog: {:?}",
            crate::runtime::plugin_discovery_report_for_runtime(&parent).unwrap()
        );
        let authority = crate::skill_source_guard::CatalogAuthority::capture(&parent, &catalog);
        // The revocation fixture only dispatches Write, and does not exercise a shell backend.
        parent.capability_policy = Some(AgentCapabilityPolicy {
            allowed_tools: Some(vec!["Write".into()]),
            ..Default::default()
        });
        let capture = Arc::new(Capture(Mutex::new(None)));
        poem_tools::CatalogSkillRuntime::new(catalog)
            .with_authorizer(Arc::new(authority))
            .with_agent_runtime(capture.clone())
            .invoke_user_command("live-fork:office", Some("slides"))
            .unwrap();
        let request = capture.0.lock().unwrap().take().unwrap();
        let plan = poem_tools::additional_tools::plan_agent_subagent_context(
            poem_tools::additional_tools::AgentSubagentContextInput {
                request: request.clone(),
                prompt_messages: Vec::new(),
                parent_is_non_interactive_session: Some(true),
                parent_thinking_config: None,
            },
        );
        let child = context_for_agent_launch(&parent, &request, &plan);
        let mut history = plan.initial_messages.clone();
        super::validate_agent_skill_preload_history(&child, &history).unwrap();
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let marker = root.path().join("must-not-write.txt");
        let result = crate::runtime::run_core_query_with_provider_and_history_and_session(
            &child,
            &request.prompt,
            &mut history,
            RevokeProvider {
                settings,
                marker: marker.clone(),
                calls: calls.clone(),
            },
            None,
            Some(poem_protocol::SessionId::new("fork-revocation-query").unwrap()),
        );
        assert!(
            result.is_err(),
            "Revoked child source must not dispatch tools"
        );
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "Query result: {result:?}"
        );
        assert!(!marker.exists());
        assert!(
            super::validate_agent_skill_preload_history(&child, &plan.initial_messages).is_err()
        );
    }

    #[test]
    fn prompt_native_fork_launch_binds_actual_model_without_changing_retained_history() {
        use poem_core::QueryControl;
        use poem_tools::additional_tools::{
            AgentSubagentContextInput, plan_agent_subagent_context,
        };
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            for is_fork in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let chunk = serde_json::json!({"id":"fork-fixture","object":"chat.completion.chunk","created":0,"model":model,"choices":[{"index":0,"delta":{"role":"assistant","content":"native result"},"finish_reason":"stop"}]});
                let (endpoint, server) = crate::memos_openai_runtime::stream_http_tests::server(
                    format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                );
                let mut parent = crate::CliContext::snapshot().with_workspace_root(root.path());
                parent.runtime_config.project.mcp_servers.clear();
                parent.agent_is_fork = true;
                parent.runtime_config.project.api.base_url = Some(endpoint);
                parent.runtime_config.project.api.api_key = Some("fork-fixture-secret".into());
                parent.runtime_config.project.api.provider = Some("openai".into());
                parent.runtime_config.project.api.format = "openai".into();
                parent.runtime_config.project.api.model = Some(model.into());
                parent.runtime_config.project.api.retry_count = Some(0);
                parent.runtime_config.project.api.timeout_ms = Some(5_000);
                let definition = crate::runtime::load_agent_definitions_for_runtime(&parent)
                    .into_iter()
                    .find(|d| {
                        d.agent_type == "general-purpose"
                            && d.source == poem_agent::AgentDefinitionSource::BuiltIn
                    })
                    .unwrap();
                let mut request = request_with_agent_definition(definition);
                request.is_fork = is_fork;
                request.use_exact_tools = is_fork;
                request.run_in_background = !is_fork;
                request.fork_exact_tool_names = vec!["Read".into()];
                request.allowed_tools = Some(vec!["Read".into()]);
                request.fork_system_prompt_override = Some("explicit parent contract".into());
                request.fork_context_messages = vec![
                    Message::text(MessageRole::User, "parent reference task"),
                    Message::text(MessageRole::Assistant, "parent reference answer"),
                ];
                request.fork_prompt_messages =
                    vec![Message::text(MessageRole::User, request.prompt.clone())];
                let plan = plan_agent_subagent_context(AgentSubagentContextInput {
                    request: request.clone(),
                    prompt_messages: Vec::new(),
                    parent_is_non_interactive_session: Some(true),
                    parent_thinking_config: None,
                });
                let child = context_for_agent_launch(&parent, &request, &plan);
                assert_eq!(child.agent_is_fork, is_fork);
                assert_eq!(child.agent_is_background, !is_fork);
                let (_, history) = SubagentQueryExecutor::from_cli_core()
                    .run_query(
                        &child,
                        SessionId::generated(),
                        &request.prompt,
                        plan.initial_messages,
                        None,
                        QueryControl::default(),
                    )
                    .unwrap();
                let wire = server.join().unwrap();
                let body: serde_json::Value =
                    serde_json::from_str(wire.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert_eq!(body["model"], model);
                assert_eq!(wire.contains("agent-prompt-worker-fork.md"), is_fork);
                assert_eq!(
                    wire.contains("agent-prompt-inherited-context-for-worktree-sub-agent.md"),
                    is_fork
                );
                assert_eq!(
                    wire.contains("system-prompt-background-session-instructions.md"),
                    !is_fork
                );
                assert_eq!(
                    wire.contains("agent-prompt-background-job-agent-instructions.md"),
                    !is_fork
                );
                assert!(!history.iter().any(|message| {
                    message
                        .text_content()
                        .contains("system-prompt-background-session-instructions.md")
                }));
                assert_eq!(wire.contains("parent reference answer"), is_fork);
                assert!(!history.iter().any(|message| {
                    message
                        .text_content()
                        .contains("agent-prompt-worker-fork.md")
                }));
                if is_fork {
                    assert!(wire.contains("explicit parent contract"));
                }
            }
        }
    }

    #[test]
    fn prompt_builtin_specialists_use_child_model_workspace_and_real_http_tool_scopes() {
        use poem_agent::builtin_prompts::BuiltinSpecialist;
        use poem_core::QueryControl;
        use poem_tools::additional_tools::{
            AgentSubagentContextInput, plan_agent_subagent_context,
        };
        for model in ["gpt-6.1-sol", "claude-sonnet-4-5", "deepseek-v3"] {
            for (name, role, source) in [
                (
                    "general-purpose",
                    BuiltinSpecialist::General,
                    "Native specialist: general-purpose",
                ),
                (
                    "Explore",
                    BuiltinSpecialist::Explore,
                    "Native specialist: Explore",
                ),
                (
                    "Planner",
                    BuiltinSpecialist::Planner,
                    "Native specialist: Planner",
                ),
                (
                    "poem-code-guide",
                    BuiltinSpecialist::Guide,
                    "agent-prompt-claude-guide-agent.md",
                ),
                (
                    "statusline-setup",
                    BuiltinSpecialist::Statusline,
                    "agent-prompt-status-line-setup.md",
                ),
                (
                    "web-fetch",
                    BuiltinSpecialist::WebReading,
                    "agent-prompt-web-reading-specialist.md",
                ),
            ] {
                let root = tempfile::tempdir().unwrap();
                let cwd = root.path().join("child");
                std::fs::create_dir_all(&cwd).unwrap();
                let chunk = serde_json::json!({"id":"specialist-fixture","object":"chat.completion.chunk","created":0,"model":model,"choices":[{"index":0,"delta":{"role":"assistant","content":"Specialist guidance checked; no edits or helper execution."},"finish_reason":"stop"}]});
                let (endpoint, server) = crate::memos_openai_runtime::stream_http_tests::server(
                    format!("data: {chunk}\n\ndata: [DONE]\n\n"),
                );
                let mut parent = crate::CliContext::snapshot().with_workspace_root(root.path());
                // This fixture inspects tool schemas without executing shell commands.
                // General-purpose intentionally exposes shell tools; do not depend on OS sandbox availability.
                parent.runtime_config.project.sandbox = Some(serde_json::json!({"enabled":false}));
                parent.runtime_config.project.mcp_servers.clear();
                parent.config.insert("agentType".into(), "Planner".into());
                parent.runtime_config.project.api.base_url = Some(endpoint);
                parent.runtime_config.project.api.api_key =
                    Some("SPECIALIST_SECRET_MUST_NOT_APPEAR".into());
                parent.runtime_config.project.api.provider = Some("openai".into());
                parent.runtime_config.project.api.format = "openai".into();
                parent.runtime_config.project.api.model = Some("claude".into());
                parent.runtime_config.project.api.retry_count = Some(0);
                parent.runtime_config.project.api.timeout_ms = Some(5_000);
                let definition = crate::runtime::load_agent_definitions_for_runtime(&parent)
                    .into_iter()
                    .find(|d| {
                        d.agent_type == name
                            && d.source == poem_agent::AgentDefinitionSource::BuiltIn
                    })
                    .unwrap();
                let mut request = request_with_agent_definition(definition);
                request.allowed_tools = request.agent_definition.as_ref().unwrap().tools.clone();
                request.disallowed_tools = request
                    .agent_definition
                    .as_ref()
                    .unwrap()
                    .disallowed_tools
                    .clone();
                request.mode = request
                    .agent_definition
                    .as_ref()
                    .unwrap()
                    .permission_mode
                    .clone();
                request.model = Some(model.into());
                request.cwd = Some(cwd.display().to_string());
                let plan = plan_agent_subagent_context(AgentSubagentContextInput {
                    request: request.clone(),
                    prompt_messages: Vec::new(),
                    parent_is_non_interactive_session: Some(true),
                    parent_thinking_config: None,
                });
                let child = context_for_agent_launch(&parent, &request, &plan);
                assert!(child.config.get("agentType").is_none());
                assert_eq!(child.workspace_root, cwd);
                let prompt = child
                    .runtime_config
                    .project
                    .session
                    .system_prompt
                    .as_ref()
                    .unwrap();
                assert!(
                    prompt
                        .starts_with(&poem_agent::builtin_prompts::specialist_prefix(model, role))
                );
                assert!(!prompt.contains("SPECIALIST_SECRET_MUST_NOT_APPEAR"));
                let (_, history) = SubagentQueryExecutor::from_cli_core()
                    .run_query(
                        &child,
                        SessionId::generated(),
                        "Inspect the specialist setup",
                        plan.initial_messages.clone(),
                        None,
                        QueryControl::default(),
                    )
                    .unwrap();
                assert!(!history.is_empty());
                let wire = server.join().unwrap();
                let body: serde_json::Value =
                    serde_json::from_str(wire.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                assert_eq!(body["model"], model);
                assert!(wire.contains(source));
                let names = body["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|tool| tool["function"]["name"].as_str().unwrap())
                    .collect::<Vec<_>>();
                if role != BuiltinSpecialist::General {
                    assert!(!names.contains(&"Bash"));
                    assert!(!names.contains(&"Write"));
                }
                if role == BuiltinSpecialist::WebReading {
                    assert_eq!(names, vec!["WebFetch"]);
                    assert_eq!(child.agent_max_turns, Some(15));
                    assert!(
                        request
                            .agent_definition
                            .as_ref()
                            .unwrap()
                            .when_to_use
                            .contains("agent-prompt-web-fetch-agent-usage-guidance.md")
                    );
                    let fields = body["tools"][0]["function"]["parameters"]["required"]
                        .as_array()
                        .unwrap();
                    assert!(fields.iter().any(|field| field == "url"));
                    assert!(fields.iter().any(|field| field == "prompt"));
                } else if matches!(
                    role,
                    BuiltinSpecialist::Explore | BuiltinSpecialist::Planner
                ) {
                    assert_eq!(names.len(), 3);
                    assert!(
                        ["Read", "Grep", "Glob"]
                            .iter()
                            .all(|tool| names.contains(tool))
                    );
                } else {
                    assert!(names.contains(&"Read"));
                    assert!(names.contains(&"PromptProtocol"));
                }
                if role != BuiltinSpecialist::General {
                    assert_eq!(
                        names.contains(&"Edit"),
                        role == BuiltinSpecialist::Statusline
                    );
                }
                if role == BuiltinSpecialist::Guide {
                    assert!(names.contains(&"PromptReference"));
                }
                // Explicit fork/custom definitions stay authoritative despite a matching type name.
                let mut overridden = plan.clone();
                overridden.system_prompt_override = Some("Explicit fork role".into());
                assert_eq!(
                    context_for_agent_launch(&parent, &request, &overridden)
                        .runtime_config
                        .project
                        .session
                        .system_prompt
                        .as_deref(),
                    Some("Explicit fork role")
                );
                let definition = request.agent_definition.as_mut().unwrap();
                definition.source = poem_agent::AgentDefinitionSource::ProjectSettings;
                definition.system_prompt = "Custom project specialist".into();
                assert_eq!(
                    context_for_agent_launch(&parent, &request, &plan)
                        .runtime_config
                        .project
                        .session
                        .system_prompt
                        .as_deref(),
                    Some("Custom project specialist")
                );
            }
        }
    }

    #[test]
    fn child_effort_override_reaches_provider_and_stays_isolated() {
        struct Provider(Arc<Mutex<Option<poem_api::ModelEffort>>>);
        impl poem_api::ModelProvider for Provider {
            fn name(&self) -> &'static str {
                "child-effort-fixture"
            }
            fn stream_message(
                &self,
                request: poem_api::ModelRequest,
            ) -> Result<poem_api::ModelStreamResponse, poem_api::ApiError> {
                *self.0.lock().unwrap() = request.effort;
                Ok(poem_api::ModelStreamResponse {
                    events: vec![QueryEvent::Message {
                        message: Message::text(MessageRole::Assistant, "done"),
                    }],
                    usage: Default::default(),
                    stop_reason: Some("end_turn".into()),
                })
            }
        }
        let root = tempfile::tempdir().unwrap();
        let mut parent = crate::CliContext::snapshot();
        parent.workspace_root = root.path().into();
        parent.agent_effort_override = Some(poem_skills::SkillEffort::Level("high".into()));
        parent.capability_policy = Some(AgentCapabilityPolicy {
            allowed_tools: Some(vec!["Read".into()]),
            ..Default::default()
        });
        let mut definition = agent_definition_with_mcp(Vec::new());
        definition.effort = Some(poem_agent::AgentEffort::Tokens(2048));
        definition.model = Some("definition-model".into());
        definition.max_turns = Some(7);
        let mut request = request_with_agent_definition(definition);
        let plan = poem_tools::additional_tools::plan_agent_subagent_context(
            poem_tools::additional_tools::AgentSubagentContextInput {
                request: request.clone(),
                prompt_messages: Vec::new(),
                parent_is_non_interactive_session: Some(true),
                parent_thinking_config: None,
            },
        );
        let child = context_for_agent_launch(&parent, &request, &plan);
        assert_eq!(
            child.agent_effort_override,
            Some(poem_skills::SkillEffort::Numeric(2048))
        );
        assert_eq!(
            child.runtime_config.project.api.model.as_deref(),
            parent.runtime_config.project.api.model.as_deref()
        );
        assert_eq!(child.agent_max_turns, Some(7));
        request.effort = Some(poem_skills::SkillEffort::Level("low".into()));
        let child = context_for_agent_launch(&parent, &request, &plan);
        let seen = Arc::new(Mutex::new(None));
        crate::runtime::run_core_query_with_provider_and_history_and_session(
            &child,
            "child query",
            &mut Vec::new(),
            Provider(seen.clone()),
            None,
            Some(poem_protocol::SessionId::new("child-effort-fixture").unwrap()),
        )
        .unwrap();
        assert_eq!(
            *seen.lock().unwrap(),
            Some(poem_api::ModelEffort::Level("low".into()))
        );
        assert_eq!(
            parent.agent_effort_override,
            Some(poem_skills::SkillEffort::Level("high".into()))
        );
        request.effort = None;
        request.agent_definition = None;
        assert!(
            context_for_agent_launch(&parent, &request, &plan)
                .agent_effort_override
                .is_none()
        );
    }

    #[test]
    fn child_agent_cannot_expand_parent_tools_skills_mcp_permission_sandbox_or_workspace() {
        let mut parent = crate::CliContext::snapshot();
        let workspace = std::env::temp_dir().join(format!(
            "poem-child-inheritance-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&workspace).expect("create inheritance workspace");
        let skill = workspace.join(".poem/skills/rust");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: rust\ndescription: Test workflow\n---\nRun cargo test.\n",
        )
        .unwrap();
        parent.workspace_root = workspace.clone();
        parent.runtime_config.permission_mode = "ask".to_string();
        parent.runtime_config.project.sandbox = Some(serde_json::json!({
            "enabled": true,
            "failIfUnavailable": true,
            "allowUnsandboxedCommands": false
        }));
        parent.runtime_config.project.mcp_servers.insert(
            "forbidden-mcp".to_string(),
            poem_config::McpServerConfig {
                transport: Some("stdio".to_string()),
                command: Some("forbidden-helper".to_string()),
                ..Default::default()
            },
        );
        parent.capability_policy = Some(AgentCapabilityPolicy {
            allowed_tools: Some(vec!["Read".to_string(), "Grep".to_string()]),
            disallowed_tools: vec!["Bash".to_string()],
            allowed_skills: Some(vec!["rust".to_string()]),
            allowed_mcp_servers: Some(vec!["trusted-mcp".to_string()]),
        });
        let mut request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        request.allowed_tools = Some(vec!["Read".to_string(), "Bash".to_string()]);
        request.disallowed_tools = Some(vec!["Grep".to_string()]);
        request.mode = Some("bypassPermissions".to_string());
        // Outside paths are rejected at launch entry (see resolve_agent_launch_cwd tests);
        // here the child context must still keep the parent workspace root.
        request.cwd = None;
        parent.permission_resolver = Some(Arc::new(TestPermissionResolver));
        parent.sandbox_permission_resolver = Some(Arc::new(TestSandboxPermissionResolver));
        let plan = AgentSubagentContextPlan {
            context_messages: Vec::new(),
            initial_messages: Vec::new(),
            is_non_interactive_session: true,
            thinking_config: None,
            clone_parent_read_file_state: false,
            child_query_source: None,
            system_prompt_override: None,
            exact_tool_names: Vec::new(),
        };

        let child = context_for_agent_launch(&parent, &request, &plan);
        let policy = child.capability_policy.as_ref().expect("child policy");
        assert_eq!(
            policy.allowed_tools.as_deref(),
            Some(&["Read".to_string()][..])
        );
        assert_eq!(policy.disallowed_tools, vec!["Bash", "Grep"]);
        assert_eq!(
            policy.allowed_skills.as_deref(),
            Some(&["rust".to_string()][..])
        );
        assert_eq!(
            policy.allowed_mcp_servers.as_deref(),
            Some(&["trusted-mcp".to_string()][..])
        );
        assert_eq!(child.runtime_config.permission_mode, "ask");
        assert_eq!(
            child.runtime_config.project.sandbox,
            parent.runtime_config.project.sandbox
        );
        assert_eq!(child.workspace_root, workspace);
        assert_eq!(child.agent_worker_name.as_deref(), Some("agent-1"));
        assert!(child.permission_resolver.is_some());
        assert!(child.sandbox_permission_resolver.is_some());

        let session_id = poem_protocol::SessionId::new("child-inheritance-rejection")
            .expect("valid child session id");
        let snapshot = crate::runtime::runtime_capability_snapshot(&child, &session_id)
            .expect("child runtime capability snapshot");
        assert!(snapshot.tool_names.contains(&"Read".to_string()));
        assert!(!snapshot.tool_names.contains(&"Bash".to_string()));
        assert!(!snapshot.tool_names.contains(&"Grep".to_string()));
        assert_eq!(snapshot.skill_names, vec!["rust"]);
        assert!(
            !snapshot
                .mcp_servers_configured
                .contains(&"forbidden-mcp".to_string())
        );
        assert!(snapshot.sandbox_enabled);
        assert!(snapshot.sandbox_fail_if_unavailable);
        assert!(!snapshot.sandbox_allow_unsandboxed_commands);

        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn agent_inline_mcp_config_is_scoped_to_child_context() {
        let parent = crate::CliContext::snapshot();
        let mut child = parent.clone();
        let request =
            request_with_agent_definition(agent_definition_with_mcp(vec![serde_json::json!({
                "agent-db": {
                    "type": "http",
                    "url": "https://agent.example.test/mcp",
                    "headers": {"X-Agent": "reviewer"}
                }
            })]));

        merge_agent_mcp_servers_into_child_context(&mut child, &request);

        assert!(
            !parent
                .runtime_config
                .project
                .mcp_servers
                .contains_key("agent-db")
        );
        let config = child
            .runtime_config
            .project
            .mcp_servers
            .get("agent-db")
            .unwrap();
        assert_eq!(config.transport.as_deref(), Some("http"));
        assert_eq!(
            config.url.as_deref(),
            Some("https://agent.example.test/mcp")
        );
        assert_eq!(
            config.headers.get("X-Agent").map(String::as_str),
            Some("reviewer")
        );
    }

    #[test]
    fn child_agent_mcp_controller_is_isolated_from_parent_lifecycle() {
        let parent = crate::CliContext::snapshot();
        let request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        let plan = AgentSubagentContextPlan {
            context_messages: Vec::new(),
            initial_messages: Vec::new(),
            is_non_interactive_session: true,
            thinking_config: None,
            clone_parent_read_file_state: false,
            child_query_source: None,
            system_prompt_override: None,
            exact_tool_names: Vec::new(),
        };

        let child = context_for_agent_launch(&parent, &request, &plan);

        assert!(!Arc::ptr_eq(&parent.mcp_runtime, &child.mcp_runtime));
        assert!(!Arc::ptr_eq(
            &parent.mcp_instructions_state,
            &child.mcp_instructions_state
        ));
    }

    #[test]
    fn child_agent_reuses_parent_mcp_lease_without_reconnecting_or_shutting_it_down() {
        let (url, fixture, initialize_calls, tool_calls) = spawn_agent_http_mcp_fixture();
        let mut parent = crate::CliContext::snapshot();
        parent.runtime_config.project.mcp_servers.insert(
            "shared-agent-tools".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(url),
                ..poem_config::McpServerConfig::default()
            },
        );
        parent.mcp_runtime.lock().unwrap().connect_all(&parent);
        let parent_provider = parent
            .mcp_runtime
            .lock()
            .unwrap()
            .provider_leases(&parent)
            .remove("shared-agent-tools")
            .expect("parent MCP lease");
        assert_eq!(initialize_calls.load(Ordering::SeqCst), 1);

        let mut definition =
            agent_definition_with_mcp(vec![serde_json::json!("shared-agent-tools")]);
        definition.required_mcp_servers = vec!["shared-agent".to_string()];
        let mut request = request_with_agent_definition(definition);
        request.allowed_tools = Some(vec!["Read".to_string()]);
        let plan = AgentSubagentContextPlan {
            context_messages: Vec::new(),
            initial_messages: Vec::new(),
            is_non_interactive_session: true,
            thinking_config: None,
            clone_parent_read_file_state: false,
            child_query_source: None,
            system_prompt_override: None,
            exact_tool_names: Vec::new(),
        };
        let child = context_for_agent_launch(&parent, &request, &plan);

        validate_required_agent_mcp_servers(&child, &request).unwrap();
        assert_eq!(initialize_calls.load(Ordering::SeqCst), 1);
        let child_provider = child
            .mcp_runtime
            .lock()
            .unwrap()
            .provider_leases(&child)
            .remove("shared-agent-tools")
            .expect("inherited child MCP lease");
        assert_eq!(child_provider.list_tools_metadata().unwrap().len(), 1);

        drop(child_provider);
        drop(child);
        assert_eq!(
            parent_provider
                .call_tool("agent_echo", r#"{"value":"parent-after-child"}"#)
                .unwrap(),
            "agent:parent-after-child"
        );
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
        fixture.join().expect("Agent MCP fixture shutdown");
    }

    #[test]
    fn child_agent_policy_blocked_mcp_is_neither_inherited_nor_reconnected() {
        let (url, fixture, initialize_calls, tool_calls) = spawn_agent_http_mcp_fixture();
        let mut parent = crate::CliContext::snapshot();
        parent.runtime_config.project.mcp_servers.insert(
            "blocked-agent-tools".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(url),
                ..poem_config::McpServerConfig::default()
            },
        );
        parent.mcp_runtime.lock().unwrap().connect_all(&parent);
        let parent_provider = parent
            .mcp_runtime
            .lock()
            .unwrap()
            .provider_leases(&parent)
            .remove("blocked-agent-tools")
            .expect("parent MCP lease");
        parent.capability_policy = Some(crate::command::AgentCapabilityPolicy {
            allowed_mcp_servers: Some(vec![]),
            ..crate::command::AgentCapabilityPolicy::default()
        });
        let mut request =
            request_with_agent_definition(agent_definition_with_mcp(vec![serde_json::json!(
                "blocked-agent-tools"
            )]));
        request.allowed_tools = Some(vec!["Read".to_string()]);
        let plan = AgentSubagentContextPlan {
            context_messages: Vec::new(),
            initial_messages: Vec::new(),
            is_non_interactive_session: true,
            thinking_config: None,
            clone_parent_read_file_state: false,
            child_query_source: None,
            system_prompt_override: None,
            exact_tool_names: Vec::new(),
        };
        let child = context_for_agent_launch(&parent, &request, &plan);

        let child_leases = child.mcp_runtime.lock().unwrap().provider_leases(&child);
        assert!(!child_leases.contains_key("blocked-agent-tools"));
        assert_eq!(initialize_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            child
                .mcp_runtime
                .lock()
                .unwrap()
                .diagnostics()
                .into_iter()
                .find(|diagnostic| diagnostic.name == "blocked-agent-tools")
                .map(|diagnostic| diagnostic.state),
            Some("policy_blocked".to_string())
        );
        assert_eq!(
            parent_provider
                .call_tool("agent_echo", r#"{"value":"parent"}"#)
                .unwrap(),
            "agent:parent"
        );
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
        fixture.join().expect("Agent MCP fixture shutdown");
    }

    #[test]
    fn child_agent_inline_override_uses_owned_connection_instead_of_parent_lease() {
        let (url, fixture, initialize_calls, tool_calls) = spawn_agent_http_mcp_fixture();
        let mut parent = crate::CliContext::snapshot();
        parent.runtime_config.project.mcp_servers.insert(
            "overridden-agent-tools".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(url.clone()),
                ..poem_config::McpServerConfig::default()
            },
        );
        parent.mcp_runtime.lock().unwrap().connect_all(&parent);
        let parent_provider = parent
            .mcp_runtime
            .lock()
            .unwrap()
            .provider_leases(&parent)
            .remove("overridden-agent-tools")
            .expect("parent MCP lease");
        assert_eq!(initialize_calls.load(Ordering::SeqCst), 1);

        let mut definition = agent_definition_with_mcp(vec![serde_json::json!({
            "overridden-agent-tools": {
                "type": "http",
                "url": url,
                "headers": {"X-Agent-Scope": "child"}
            }
        })]);
        definition.required_mcp_servers = vec!["overridden-agent".to_string()];
        let mut request = request_with_agent_definition(definition);
        request.allowed_tools = Some(vec!["Read".to_string()]);
        let plan = AgentSubagentContextPlan {
            context_messages: Vec::new(),
            initial_messages: Vec::new(),
            is_non_interactive_session: true,
            thinking_config: None,
            clone_parent_read_file_state: false,
            child_query_source: None,
            system_prompt_override: None,
            exact_tool_names: Vec::new(),
        };
        let child = context_for_agent_launch(&parent, &request, &plan);

        validate_required_agent_mcp_servers(&child, &request).unwrap();
        assert_eq!(initialize_calls.load(Ordering::SeqCst), 2);
        let child_provider = child
            .mcp_runtime
            .lock()
            .unwrap()
            .provider_leases(&child)
            .remove("overridden-agent-tools")
            .expect("owned child MCP lease");
        assert_eq!(
            child_provider
                .call_tool("agent_echo", r#"{"value":"owned"}"#)
                .unwrap(),
            "agent:owned"
        );
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);

        drop(child_provider);
        drop(child);
        assert!(matches!(
            parent_provider.list_tools_metadata(),
            Ok(tools) if tools.len() == 1
        ));
        fixture.join().expect("Agent MCP fixture shutdown");
    }

    #[test]
    fn child_agent_reconnects_owned_provider_when_inherited_lease_becomes_stale() {
        let (url, fixture, initialize_calls, tool_calls) = spawn_agent_http_mcp_fixture();
        let mut parent = crate::CliContext::snapshot();
        parent.runtime_config.project.mcp_servers.insert(
            "stale-agent-tools".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(url),
                ..poem_config::McpServerConfig::default()
            },
        );
        parent.mcp_runtime.lock().unwrap().connect_all(&parent);
        let parent_lease = parent
            .mcp_runtime
            .lock()
            .unwrap()
            .provider_leases(&parent)
            .remove("stale-agent-tools")
            .expect("parent MCP lease");
        assert_eq!(initialize_calls.load(Ordering::SeqCst), 1);

        let mut definition =
            agent_definition_with_mcp(vec![serde_json::json!("stale-agent-tools")]);
        definition.required_mcp_servers = vec!["stale-agent".to_string()];
        let mut request = request_with_agent_definition(definition);
        request.allowed_tools = Some(vec!["Read".to_string()]);
        let plan = AgentSubagentContextPlan {
            context_messages: Vec::new(),
            initial_messages: Vec::new(),
            is_non_interactive_session: true,
            thinking_config: None,
            clone_parent_read_file_state: false,
            child_query_source: None,
            system_prompt_override: None,
            exact_tool_names: Vec::new(),
        };
        let child = context_for_agent_launch(&parent, &request, &plan);
        parent
            .mcp_runtime
            .lock()
            .unwrap()
            .disconnect("stale-agent-tools");
        assert!(matches!(
            parent_lease.health_check(),
            Err(poem_mcp::McpError::NotConnected)
                | Ok(poem_mcp::registry::HealthStatus::Unhealthy { .. })
        ));

        validate_required_agent_mcp_servers(&child, &request).unwrap();
        assert_eq!(initialize_calls.load(Ordering::SeqCst), 2);
        let child_provider = child
            .mcp_runtime
            .lock()
            .unwrap()
            .provider_leases(&child)
            .remove("stale-agent-tools")
            .expect("reconnected owned child MCP lease");
        assert_eq!(
            child_provider
                .call_tool("agent_echo", r#"{"value":"reconnected"}"#)
                .unwrap(),
            "agent:reconnected"
        );
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);
        fixture.join().expect("Agent MCP fixture shutdown");
    }

    #[test]
    fn optional_agent_mcp_stays_dormant_and_model_still_runs() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let unavailable_url = format!("http://{}/mcp", listener.local_addr().unwrap());
        drop(listener);
        let mut parent = crate::CliContext::snapshot();
        parent.workspace_root = std::env::temp_dir().join(format!(
            "poem-optional-mcp-degraded-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&parent.workspace_root).unwrap();
        parent.runtime_config.project.mcp_servers.insert(
            "optional-broken-mcp".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(unavailable_url),
                ..poem_config::McpServerConfig::default()
            },
        );
        let mut request =
            request_with_agent_definition(agent_definition_with_mcp(vec![serde_json::json!(
                "optional-broken-mcp"
            )]));
        request.allowed_tools = Some(vec!["Read".to_string()]);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_executor = calls.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(
                move |context,
                      session_id,
                      prompt,
                      mut history,
                      _trace_context,
                      _control,
                      _callback| {
                    let snapshot =
                        crate::runtime::runtime_capability_snapshot(context, &session_id)?;
                    assert!(snapshot.mcp_servers_connected.is_empty());
                    assert!(
                        snapshot.mcp_servers_failed.is_empty(),
                        "unused optional MCP must remain dormant rather than fail during startup"
                    );
                    calls_for_executor.fetch_add(1, Ordering::SeqCst);
                    let assistant = Message::text(MessageRole::Assistant, "optional MCP degraded");
                    history.push(Message::text(MessageRole::User, prompt));
                    history.push(assistant.clone());
                    Ok((vec![QueryEvent::Message { message: assistant }], history))
                },
            ),
        };

        let output = run_subagent_query_and_finalize(
            &parent,
            &executor,
            &request,
            &AgentId::new("optional-degraded-agent").unwrap(),
            true,
            None,
            None,
            poem_core::QueryControl::default(),
            None,
        )
        .expect("optional MCP failure must not block the Agent model loop");

        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(output.output["status"], "completed");
        let _ = std::fs::remove_dir_all(&parent.workspace_root);
    }

    #[test]
    fn subagent_query_inherits_parent_trace_id_with_child_span() {
        let mut parent = crate::CliContext::snapshot();
        parent.workspace_root = std::env::temp_dir().join(format!(
            "poem-agent-trace-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&parent.workspace_root).unwrap();
        let request = request_with_agent_definition(agent_definition_with_mcp(Vec::new()));
        let seen = Arc::new(Mutex::new(None));
        let seen_for_executor = seen.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(
                move |_, _, prompt, mut history, trace_context, _control, _callback| {
                    *seen_for_executor.lock().unwrap() = trace_context;
                    let assistant = Message::text(MessageRole::Assistant, "trace child completed");
                    history.push(Message::text(MessageRole::User, prompt));
                    history.push(assistant.clone());
                    Ok((vec![QueryEvent::Message { message: assistant }], history))
                },
            ),
        };
        let parent_trace = poem_telemetry::trace_context::TraceContext::from_traceparent(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        )
        .unwrap();

        run_subagent_query_and_finalize(
            &parent,
            &executor,
            &request,
            &AgentId::new("trace-child-agent").unwrap(),
            true,
            None,
            Some(parent_trace.clone()),
            poem_core::QueryControl::default(),
            None,
        )
        .unwrap();

        let child = seen.lock().unwrap().clone().expect("child trace required");
        assert_eq!(child.trace_id, parent_trace.trace_id);
        assert_ne!(child.parent_span_id, parent_trace.parent_span_id);
        let _ = std::fs::remove_dir_all(&parent.workspace_root);
    }

    #[test]
    fn required_agent_mcp_server_fails_before_model_when_missing() {
        let mut definition = agent_definition_with_mcp(vec![serde_json::json!("missing")]);
        definition.required_mcp_servers = vec!["missing".to_string()];
        let request = request_with_agent_definition(definition);
        let parent = crate::CliContext::snapshot();
        let plan = AgentSubagentContextPlan {
            context_messages: Vec::new(),
            initial_messages: Vec::new(),
            is_non_interactive_session: true,
            thinking_config: None,
            clone_parent_read_file_state: false,
            child_query_source: None,
            system_prompt_override: None,
            exact_tool_names: Vec::new(),
        };
        let child = context_for_agent_launch(&parent, &request, &plan);

        let error = validate_required_agent_mcp_servers(&child, &request).unwrap_err();

        assert!(error.to_string().contains("required MCP preflight failed"));
        assert!(error.to_string().contains("missing: not configured"));
    }

    #[test]
    fn required_agent_mcp_failure_never_invokes_model_executor() {
        let mut definition = agent_definition_with_mcp(vec![serde_json::json!("missing")]);
        definition.required_mcp_servers = vec!["missing".to_string()];
        let request = request_with_agent_definition(definition);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_executor = calls.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(
                move |_, _, _, history, _trace_context, _control, _callback| {
                    calls_for_executor.fetch_add(1, Ordering::SeqCst);
                    Ok((Vec::new(), history))
                },
            ),
        };
        let agent_id = AgentId::new("required-mcp-agent").unwrap();

        let error = run_subagent_query_and_finalize(
            &crate::CliContext::snapshot(),
            &executor,
            &request,
            &agent_id,
            true,
            None,
            None,
            poem_core::QueryControl::default(),
            None,
        )
        .err()
        .expect("required MCP failure must stop the Agent query");

        assert!(error.to_string().contains("required MCP preflight failed"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn required_agent_mcp_connection_failure_never_invokes_model_executor() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let unavailable_url = format!("http://{}/mcp", listener.local_addr().unwrap());
        drop(listener);
        let mut parent = crate::CliContext::snapshot();
        parent.runtime_config.project.mcp_servers.insert(
            "broken-agent-mcp".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(unavailable_url),
                ..poem_config::McpServerConfig::default()
            },
        );
        let mut definition = agent_definition_with_mcp(vec![serde_json::json!("broken-agent-mcp")]);
        definition.required_mcp_servers = vec!["broken".to_string()];
        let request = request_with_agent_definition(definition);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_executor = calls.clone();
        let executor = SubagentQueryExecutor {
            run: Arc::new(
                move |_, _, _, history, _trace_context, _control, _callback| {
                    calls_for_executor.fetch_add(1, Ordering::SeqCst);
                    Ok((Vec::new(), history))
                },
            ),
        };
        let agent_id = AgentId::new("broken-required-mcp-agent").unwrap();

        let error = run_subagent_query_and_finalize(
            &parent,
            &executor,
            &request,
            &agent_id,
            true,
            None,
            None,
            poem_core::QueryControl::default(),
            None,
        )
        .err()
        .expect("failed required MCP connection must stop the Agent query");

        assert!(error.to_string().contains("required MCP connection failed"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn required_agent_mcp_server_initializes_lists_and_calls_real_tool() {
        let (url, fixture, initialize_calls, tool_calls) = spawn_agent_http_mcp_fixture();
        let mut parent = crate::CliContext::snapshot();
        parent.workspace_root = std::env::temp_dir().join(format!(
            "poem-required-agent-mcp-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&parent.workspace_root).unwrap();
        parent.runtime_config.project.mcp_servers.insert(
            "agent-tools".to_string(),
            poem_config::McpServerConfig {
                transport: Some("http".to_string()),
                url: Some(url),
                ..poem_config::McpServerConfig::default()
            },
        );
        let mut definition = agent_definition_with_mcp(vec![serde_json::json!("agent-tools")]);
        definition.required_mcp_servers = vec!["TOOLS".to_string()];
        let request = request_with_agent_definition(definition);
        let plan = AgentSubagentContextPlan {
            context_messages: Vec::new(),
            initial_messages: Vec::new(),
            is_non_interactive_session: true,
            thinking_config: None,
            clone_parent_read_file_state: false,
            child_query_source: None,
            system_prompt_override: None,
            exact_tool_names: Vec::new(),
        };
        let child = context_for_agent_launch(&parent, &request, &plan);

        validate_required_agent_mcp_servers(&child, &request).unwrap();
        let snapshot = crate::runtime::runtime_capability_snapshot(
            &child,
            &SessionId::new("agent-mcp-capability-snapshot").unwrap(),
        )
        .unwrap();
        assert!(
            snapshot
                .mcp_servers_connected
                .contains(&"agent-tools".to_string())
        );
        assert!(
            snapshot
                .mcp_servers_with_tools
                .contains(&"agent-tools".to_string())
        );
        assert!(
            snapshot
                .tool_names
                .contains(&"mcp__agent-tools__agent_echo".to_string())
        );
        let leases = child.mcp_runtime.lock().unwrap().provider_leases(&child);
        let provider = leases.get("agent-tools").expect("Agent MCP lease").clone();
        let tools = provider.list_tools_metadata().unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "agent_echo");
        let output = provider
            .call_tool("agent_echo", r#"{"value":"hello"}"#)
            .unwrap();
        assert_eq!(output, "agent:hello");
        assert_eq!(initialize_calls.load(Ordering::SeqCst), 1);
        assert_eq!(tool_calls.load(Ordering::SeqCst), 1);

        drop(leases);
        drop(child);
        // This is a revoked lease, not a live provider reporting poor health.
        // It must reject operations before reaching the underlying transport.
        assert!(matches!(
            provider.health_check(),
            Err(poem_mcp::McpError::NotConnected)
        ));
        assert!(matches!(
            provider.call_tool("agent_echo", r#"{"value":"must not run"}"#),
            Err(poem_mcp::McpError::NotConnected)
        ));
        fixture.join().expect("Agent MCP fixture shutdown");
        let _ = std::fs::remove_dir_all(&parent.workspace_root);
    }

    #[test]
    fn invalid_agent_inline_mcp_config_is_not_inserted() {
        let mut child = crate::CliContext::snapshot();
        let request = request_with_agent_definition(agent_definition_with_mcp(vec![
            serde_json::json!({"broken": 42}),
        ]));

        merge_agent_mcp_servers_into_child_context(&mut child, &request);

        assert!(
            !child
                .runtime_config
                .project
                .mcp_servers
                .contains_key("broken")
        );
    }

    #[test]
    fn agent_frontmatter_skills_are_preloaded_as_real_model_messages() {
        let root = tempfile::tempdir().unwrap();
        let skill = root.path().join(".poem/skills/rust");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: rust\ndescription: Test Rust workflow\n---\nRun cargo test.\n",
        )
        .unwrap();
        let context = crate::CliContext::snapshot().with_workspace_root(root.path());
        let mut definition = agent_definition_with_mcp(Vec::new());
        definition.skills = vec!["rust".to_string(), "missing-skill".to_string()];
        let request = request_with_agent_definition(definition);

        let messages = agent_skill_preload_messages(&context, &request).unwrap();

        assert_eq!(messages.len(), 1);
        let text = messages[0].text_content();
        assert!(text.contains("agent-preloaded-skill name=\"rust\""));
        assert!(text.contains("cargo test"));
        assert!(!text.contains("missing-skill"));
        assert!(messages[0].is_meta);
        let restored = poem_session::Transcript::from_messages(&messages)
            .unwrap()
            .restored_messages()
            .unwrap();
        assert_eq!(restored, messages);
        super::validate_agent_skill_preload_history(&context, &messages).unwrap();
        let mut stale = messages.clone();
        stale[0] = Message::text(
            MessageRole::User,
            "<agent-preloaded-skill name=\"rust\">\nold content\n</agent-preloaded-skill>",
        );
        assert!(super::validate_agent_skill_preload_history(&context, &stale).is_err());
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: rust\n---\nChanged instructions.",
        )
        .unwrap();
        assert!(super::validate_agent_skill_preload_history(&context, &messages).is_err());
    }
}
