//! 会话级 Agent / SendMessage 共享状态（对齐 TS 单进程 AppState 中的 orchestrator + tasks）。

use poem_agent::{
    AgentId, AgentLifecycleEventPage, AgentMailboxSnapshot, AgentOrchestrator,
    DurableAgentControlPlane, DurableAgentSupervisor,
};
use poem_core::CancellationToken;
use poem_i18n::{t, t_with_params};
use poem_protocol::SessionId;
use poem_task::{
    Task, TaskManager, TaskOutputDiskStore, WorkAgentProjection, WorkGraph, WorkTodoProjection,
};
use poem_tools::{FileTodoStorage, TodoItem, TodoStorage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};

#[path = "agent_worker_control_tools.rs"]
mod worker_control;
pub(crate) use worker_control::{InterruptAgentTool, ResumeAgentTool};

#[path = "agent_conversation_tool.rs"]
mod conversation;
pub(crate) use conversation::ReadAgentConversationTool;

#[cfg(test)]
#[path = "agent_wait_tests.rs"]
mod agent_wait_tests;

// Serializes short durable writes with GUI parent-session retirement. Never hold
// this guard while waiting for a model, tool, or worker thread.
static SESSION_IO: Mutex<()> = Mutex::new(());
pub fn session_io_guard() -> MutexGuard<'static, ()> {
    SESSION_IO.lock().unwrap_or_else(|error| error.into_inner())
}

fn same_storage_root(a: &std::path::Path, b: &std::path::Path) -> bool {
    let normalize = |path: &std::path::Path| {
        let path = poem_config::cache_migration::redirected_directory(path)
            .unwrap_or_else(|_| path.to_path_buf());
        let path = path.canonicalize().unwrap_or_else(|_| {
            if path.is_absolute() {
                path
            } else {
                std::env::current_dir().unwrap_or_default().join(path)
            }
        });
        let text = path
            .to_string_lossy()
            .replace('\\', "/")
            .trim_start_matches("//?/")
            .to_string();
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    };
    normalize(a) == normalize(b)
}

fn registry_lock<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poisoned| {
        tracing::error!("{}", t("cli.log.sessionRegistryPoisoned"));
        poisoned.into_inner()
    })
}

/// 单个 CLI 会话的 agent 运行时句柄。
#[derive(Clone)]
pub struct SessionAgentHandles {
    pub session_id: SessionId,
    pub owner_session_id: String,
    pub generation: String,
    /// 跨进程 durable Agent supervisor。
    pub supervisor: Arc<DurableAgentSupervisor>,
    /// Durable lifecycle/budget/mailbox authority.
    pub control_plane: Arc<DurableAgentControlPlane>,
    /// 子 agent 编排器（SendMessage `queue_pending_message` 目标）。
    pub orchestrator: Arc<Mutex<AgentOrchestrator>>,
    /// 后台 Agent / shell 任务簿记。
    pub task_manager: Arc<Mutex<TaskManager>>,
    /// 子 agent output 磁盘存储。
    pub output_store: Arc<TaskOutputDiskStore>,
    /// Ensures recovered background workers are scheduled once per process/session.
    pub recovery_started: Arc<AtomicBool>,
    /// 当前进程内仍在执行的后台 Agent 取消令牌。
    ///
    /// 该注册表属于 session，而不是某一次工具注册生成的 `CliAgentRuntime`。这样 CLI、
    /// TUI、GUI 以及后续 query 重建出的 runtime 都能停止同一个真实 worker。
    pub(crate) active_agent_cancellations: Arc<Mutex<BTreeMap<AgentId, CancellationToken>>>,
    tasks_output_root: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWorkGraphSnapshot {
    pub session_id: String,
    pub graph: WorkGraph,
    pub tasks: Vec<Task>,
    pub todos: Vec<TodoItem>,
    pub agents: Vec<WorkAgentProjection>,
}

/// Read the bound conversation's durable agent ledger; never launch a worker.
pub(crate) struct ListAgentsTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

/// Agent inspection tools are bound to the identity already captured by `CliContext`.
/// `None` denotes the main conversation; a child can inspect only its own descendants.
#[derive(Clone)]
pub(crate) struct AgentToolScope {
    caller: Option<AgentId>,
}

impl AgentToolScope {
    pub(crate) fn for_context(context: &crate::CliContext) -> Option<Self> {
        let caller = match context.agent_worker_name.as_deref() {
            None => None,
            Some(name) => Some(AgentId::new(name.to_string()).ok()?),
        };
        Some(Self { caller })
    }

    fn visible_ids(
        &self,
        handles: &SessionAgentHandles,
    ) -> Result<std::collections::BTreeSet<AgentId>, String> {
        handles
            .supervisor
            .snapshot()
            .map(|snapshot| self.visible_ids_in_snapshot(&snapshot))
            .map_err(|error| error.to_string())
    }

    fn visible_ids_in_snapshot(
        &self,
        snapshot: &poem_agent::AgentOrchestratorSnapshot,
    ) -> std::collections::BTreeSet<AgentId> {
        if let Some(caller) = self.caller.as_ref() {
            if !snapshot
                .runs
                .iter()
                .any(|run| run.spec.id == *caller && !run.is_terminal())
            {
                return std::collections::BTreeSet::new();
            }
            return poem_agent::durable_control_plane::descendants_of(snapshot, Some(caller))
                .into_iter()
                .map(|item| item.id)
                .collect();
        }
        snapshot
            .runs
            .iter()
            .map(|run| run.spec.id.clone())
            .collect()
    }
}

fn valid_channel_topic(topic: &str) -> bool {
    !topic.is_empty()
        && topic.len() <= 64
        && !topic.starts_with('.')
        && topic.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

fn valid_channel_id(channel_id: &str) -> bool {
    channel_id.starts_with("channel-") && valid_channel_topic(channel_id)
}

fn configured_max_active_agents(value: Option<&str>) -> Result<Option<usize>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    let limit = value
        .parse::<usize>()
        .map_err(|_| "POEM_AGENT_MAX_ACTIVE_AGENTS must be a non-negative integer".to_string())?;
    Ok((limit > 0).then_some(limit))
}

/// Return the channel id only for a durable channel-post record with a valid
/// shared post digest. Historical mailbox copies remain proof of prior channel
/// membership after the Agent unsubscribes.
fn agent_channel_record_topic(record: &poem_agent::PendingAgentMessageRecord) -> Option<&str> {
    let (header, _) = record.content.split_once('\n')?;
    let header = header.strip_prefix("[Agent channel #")?.strip_suffix(']')?;
    let (topic, sender) = header.split_once(" from ")?;
    if !valid_channel_id(topic) || sender.is_empty() {
        return None;
    }
    let mut id_parts = record.message_id.split(':');
    if id_parts.next() != Some("agent-channel") {
        return None;
    }
    let digest = id_parts.next()?;
    if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(topic)
}

/// Outgoing channel copies are evidence, never queued deliveries. Reuse the
/// history parser without claiming a lease or ack for the publisher's own post.
fn agent_channel_outbox_record(
    run: &poem_agent::agent::AgentRun,
    message: &poem_agent::AgentMessage,
) -> Option<poem_agent::PendingAgentMessageRecord> {
    let poem_agent::MessageType::Custom(id) = &message.message_type else {
        return None;
    };
    if message.from != run.spec.id || !id.ends_with(":outbox") {
        return None;
    }
    let record = poem_agent::PendingAgentMessageRecord {
        message_id: id.clone(),
        content: message.content.clone(),
        queued_at_ms: message.timestamp_ms,
        drained_at_ms: None,
        delivery_attempts: 0,
        leased_at_ms: None,
        acked_at_ms: None,
    };
    let topic = agent_channel_record_topic(&record)?;
    if message.to.as_str() != topic {
        return None;
    }
    let header = record.content.split_once('\n')?.0;
    let sender = header
        .strip_prefix(&format!("[Agent channel #{topic} from "))?
        .strip_suffix(']')?;
    if sender
        .split_once(" reply_to=")
        .map_or(sender, |(sender, _)| sender)
        != run.spec.id.as_str()
    {
        return None;
    }
    Some(record)
}

fn agent_channel_topics(run: &poem_agent::agent::AgentRun) -> std::collections::BTreeSet<String> {
    run.spec
        .subscriptions
        .iter()
        .filter(|topic| valid_channel_id(topic))
        .cloned()
        .chain(
            run.pending_message_history
                .iter()
                .filter_map(agent_channel_record_topic)
                .map(str::to_string),
        )
        .chain(
            run.outbox
                .iter()
                .filter_map(|message| agent_channel_outbox_record(run, message))
                .filter_map(|record| agent_channel_record_topic(&record).map(str::to_string)),
        )
        .collect()
}

fn agent_channel_topics_with_history(
    run: &poem_agent::agent::AgentRun,
    archive: &[poem_agent::AgentChannelArchivePost],
    registry: &BTreeMap<String, poem_agent::AgentChannelMetadata>,
) -> std::collections::BTreeSet<String> {
    let mut topics = agent_channel_topics(run);
    topics.extend(
        archive
            .iter()
            .filter(|post| post.member_ids.contains(&run.spec.id))
            .map(|post| post.topic.clone()),
    );
    topics.extend(
        registry
            .iter()
            .filter(|(_, metadata)| metadata.member_ids.contains(&run.spec.id))
            .map(|(topic, _)| topic.clone()),
    );
    topics
}

impl poem_tools::Tool for ListAgentsTool {
    fn name(&self) -> &str {
        "ListAgents"
    }
    fn description(&self) -> &str {
        "List the bound native conversation's durable Agent records with actual identifiers, roles, recorded lifecycle status, parent/depth metadata and the count of unacknowledged queued messages. Includes completed history; does not assert live threads, available concurrency slots or resumability. Does not return prompts, output bodies or mailbox messages, and does not spawn, message, interrupt or stop an agent."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{},"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if !input.is_empty() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.listAgentsNoArgs"),
            });
        }
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        let snapshot =
            self.0
                .supervisor
                .snapshot()
                .map_err(|error| poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
        let visible = self.1.visible_ids_in_snapshot(&snapshot);
        let agents = snapshot.runs.into_iter().filter(|run| visible.contains(&run.spec.id)).map(|run| {
            let pending_message_count = run.pending_messages.len();
            serde_json::json!({
                "agent_id":run.spec.id.as_str(),"parent_id":run.control_parent.as_ref().map(AgentId::as_str),
                "depth":run.control_depth,"role":run.spec.role,"background":run.spec.background,
                "status":run.status.as_legacy_str(),"pending_message_count":pending_message_count
            })
        }).collect::<Vec<_>>();
        Ok(poem_tools::ToolExecution::new(poem_protocol::ToolResult::new(call.id.clone(),serde_json::json!({
            "scope":"native_session_agent_ledger","session_id":self.0.session_id.as_str(),
            "observation":"durable supervisor snapshot, including terminal history; not process liveness, thread-tree completeness or authorization",
            "count":agents.len(),"agents":agents
        }).to_string(),false),Vec::new()))
    }
}

/// Non-destructive cursor reads of the bound conversation's durable events.
pub(crate) struct ReadAgentEventsTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

impl poem_tools::Tool for ReadAgentEventsTool {
    fn name(&self) -> &str {
        "ReadAgentEvents"
    }
    fn description(&self) -> &str {
        "Read native Agent lifecycle metadata in durable order for the bound conversation. Optional cursor is the number of preceding events (default 0); limit is 1..1000 (default 100). Continue with next_cursor while remaining is positive. Optional timeout_ms (0..30000, default 0) waits for a new visible lifecycle event at the supplied cursor. Authorization and pagination use the same current verified snapshot on every observation; a child caller must remain active. Reading neither removes events nor acknowledges messages; the same cursor can be replayed. Returns no prompt, output, error or mailbox bodies. This is lifecycle metadata observation, not mailbox/steered-input waiting, idleness, GitHub/scheduled/cross-session notification delivery, worker liveness or authorization."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{
            "cursor":{"type":"integer","minimum":0,"default":0},
            "limit":{"type":"integer","minimum":1,"maximum":1000,"default":100},
            "timeout_ms":{"type":"integer","minimum":0,"maximum":30000,"default":0}
        },"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        self.execute_with_control(call, &poem_tools::ToolExecutionControl::new())
    }
    fn execute_with_control(
        &self,
        call: &poem_protocol::ToolUse,
        control: &poem_tools::ToolExecutionControl,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input
            .keys()
            .any(|key| !matches!(key.as_str(), "cursor" | "limit" | "timeout_ms"))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "ReadAgentEvents accepts cursor, limit and timeout_ms".into(),
            });
        }
        let cursor = input
            .get("cursor")
            .map(|value| {
                value
                    .as_u64()
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: t("cli.sessionAgentState.cursorInvalid"),
                    })
            })
            .transpose()?
            .unwrap_or(0);
        let limit = input
            .get("limit")
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: t("cli.sessionAgentState.limitInvalid"),
                    })
            })
            .transpose()?
            .unwrap_or(100);
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        if limit == 0 || limit > 1000 {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.limitInvalid"),
            });
        }
        let timeout_ms = input
            .get("timeout_ms")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|value| *value <= 30_000)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason:
                            "ReadAgentEvents timeout_ms must be an integer from 0 through 30000"
                                .into(),
                    })
            })
            .transpose()?
            .unwrap_or(0);
        let timeout = std::time::Duration::from_millis(timeout_ms);
        let started = std::time::Instant::now();
        let (page, visible) = loop {
            if control.is_timed_out() {
                return Err(poem_tools::ToolError::TimedOut {
                    tool_name: self.name().into(),
                });
            }
            if control.is_cancelled() {
                return Err(poem_tools::ToolError::Cancelled);
            }
            if !self.0.is_current() {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: t("cli.sessionAgentState.staleGeneration"),
                });
            }
            let (page, visible) = self
                .0
                .supervisor
                .event_page_for_caller(cursor, limit, self.1.caller.as_ref())
                .map_err(|error| poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
            if control.is_timed_out() {
                return Err(poem_tools::ToolError::TimedOut {
                    tool_name: self.name().into(),
                });
            }
            if control.is_cancelled() {
                return Err(poem_tools::ToolError::Cancelled);
            }
            if !self.0.is_current() {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: t("cli.sessionAgentState.staleGeneration"),
                });
            }
            if !page.events.is_empty() || started.elapsed() >= timeout {
                break (page, visible);
            }
            // This observer never installs or replaces a worker mailbox slot.
            // Rechecks see independent-process commits without a local signal.
            std::thread::sleep(
                timeout
                    .saturating_sub(started.elapsed())
                    .min(std::time::Duration::from_millis(100)),
            );
        };
        let events=page.events.iter().enumerate().map(|(offset,event)| {
            use poem_agent::AgentLifecycleEvent::*;
            let (kind,id,from,to,progress)=match event {
                Created{id}=>("created",id,None,None,None),
                Started{id}=>("started",id,None,None,None),
                MessageReceived{id,from}=>("message_received",id,visible.contains(from).then_some(from),None,None),
                MessageSent{id,to}=>("message_sent",id,None,visible.contains(to).then_some(to),None),
                ProgressUpdated{id,percent}=>("progress_updated",id,None,None,Some(percent)),
                Finished{id}=>("finished",id,None,None,None),
                Failed{id,..}=>("failed",id,None,None,None),
                Cancelled{id}=>("cancelled",id,None,None,None),
                Backgrounded{id}=>("backgrounded",id,None,None,None),
            };
            serde_json::json!({"event_index":page.cursor+offset as u64,"kind":kind,"agent_id":id.as_str(),
                "from":from.as_ref().map(|id|id.as_str()),"to":to.as_ref().map(|id|id.as_str()),"progress_percent":progress})
        }).collect::<Vec<_>>();
        let has_events = !events.is_empty();
        let mut result = serde_json::json!({
            "scope":"native_session_agent_lifecycle_events","session_id":self.0.session_id.as_str(),
            "cursor":page.cursor,"next_cursor":page.next_cursor,"total_events":page.total_events,
            "remaining":page.total_events-page.next_cursor,"events":events,
            "observation":"non-destructive durable metadata snapshot; no delivery acknowledgement, mailbox contents, wall-clock timestamps or process-liveness assertion"
        });
        if timeout_ms > 0 {
            result["timed_out"] = serde_json::json!(!has_events);
            result["elapsed_ms"] = serde_json::json!(started.elapsed().as_millis() as u64);
        }
        Ok(poem_tools::ToolExecution::new(
            poem_protocol::ToolResult::new(call.id.clone(), result.to_string(), false),
            Vec::new(),
        ))
    }
}

/// Bounded, non-consuming observation of one or more native durable Agents.
pub(crate) struct WaitAgentTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

impl poem_tools::Tool for WaitAgentTool {
    fn name(&self) -> &str {
        "WaitAgent"
    }
    fn description(&self) -> &str {
        "Wait for known native Agents in your bound subtree. Supply exactly one of agent_id (legacy single-target response) or agent_ids (1..32 unique IDs; returns every observed status and ready_agent_ids). Returns when any target is terminal, or when the timeout expires. Set wait_for=terminal_or_waiting to also return for a nonterminal paused/waiting Agent; default terminal preserves existing behavior. timeout_ms defaults to 10000, ranges from 0 to 30000, and 0 takes an immediate snapshot. All targets are checked together from one durable snapshot on every observation. No prompts, output or mailbox bodies are returned. Reading never consumes messages, starts or changes workers. Cancellation stops this observation, not the worker. Does not promise mailbox notifications, steered-input delivery or process liveness."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{
            "agent_id":{"type":"string","minLength":1},
            "agent_ids":{"type":"array","items":{"type":"string","minLength":1},"minItems":1,"maxItems":32,"uniqueItems":true},
            "wait_for":{"type":"string","enum":["terminal","terminal_or_waiting"],"default":"terminal"},
            "timeout_ms":{"type":"integer","minimum":0,"maximum":30000,"default":10000}
        },"oneOf":[{"required":["agent_id"]},{"required":["agent_ids"]}],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        self.execute_with_control(call, &poem_tools::ToolExecutionControl::new())
    }
    fn execute_with_control(
        &self,
        call: &poem_protocol::ToolUse,
        control: &poem_tools::ToolExecutionControl,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        let invalid = |reason: &str| poem_tools::ToolError::InvalidInput {
            reason: reason.into(),
        };
        if input.keys().any(|key| {
            !matches!(
                key.as_str(),
                "agent_id" | "agent_ids" | "wait_for" | "timeout_ms"
            )
        }) {
            return Err(invalid(
                "WaitAgent accepts exactly one of agent_id or agent_ids, and optional wait_for and timeout_ms",
            ));
        }
        let batch = input.contains_key("agent_ids");
        let names = match (input.get("agent_id"), input.get("agent_ids")) {
            (Some(id), None) => vec![
                id.as_str()
                    .ok_or_else(|| invalid("agent_id must be a string"))?,
            ],
            (None, Some(ids)) => ids
                .as_array()
                .filter(|ids| !ids.is_empty() && ids.len() <= 32)
                .ok_or_else(|| invalid("agent_ids must contain 1 through 32 unique strings"))?
                .iter()
                .map(|id| {
                    id.as_str()
                        .ok_or_else(|| invalid("agent_ids must contain only strings"))
                })
                .collect::<Result<Vec<_>, _>>()?,
            _ => {
                return Err(invalid(
                    "WaitAgent requires exactly one of agent_id or agent_ids",
                ));
            }
        };
        let ids = names
            .into_iter()
            .map(|name| {
                AgentId::new(name).map_err(|error| poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        if ids.iter().collect::<std::collections::BTreeSet<_>>().len() != ids.len() {
            return Err(invalid("agent_ids must not contain duplicate IDs"));
        }
        let wait_for = input
            .get("wait_for")
            .map(|value| {
                value
                    .as_str()
                    .filter(|value| matches!(*value, "terminal" | "terminal_or_waiting"))
                    .ok_or_else(|| invalid("wait_for must be terminal or terminal_or_waiting"))
            })
            .transpose()?
            .unwrap_or("terminal");
        let timeout = input
            .get("timeout_ms")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|value| *value <= 30000)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "WaitAgent timeout_ms must be an integer from 0 through 30000"
                            .into(),
                    })
            })
            .transpose()?
            .unwrap_or(10000);
        let timeout = std::time::Duration::from_millis(timeout);
        let started = std::time::Instant::now();
        loop {
            if control.is_timed_out() {
                return Err(poem_tools::ToolError::TimedOut {
                    tool_name: self.name().into(),
                });
            }
            if control.is_cancelled() {
                return Err(poem_tools::ToolError::Cancelled);
            }
            if !self.0.is_current() {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: t("cli.sessionAgentState.staleGeneration"),
                });
            }
            let snapshot = self.0.supervisor.snapshot().map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
            let visible = self.1.visible_ids_in_snapshot(&snapshot);
            if ids.iter().any(|id| !visible.contains(id)) {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: t("cli.sessionAgentState.notRegisteredInConversation"),
                });
            }
            let runs = ids
                .iter()
                .map(|id| {
                    snapshot
                        .runs
                        .iter()
                        .find(|run| run.spec.id == *id)
                        .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                            reason: t("cli.sessionAgentState.notRegisteredInConversation"),
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let ready = |run: &poem_agent::agent::AgentRun| {
                run.is_terminal()
                    || (wait_for == "terminal_or_waiting"
                        && run.status == poem_agent::AgentStatus::WaitingForMessage)
            };
            let any_ready = runs.iter().any(|run| ready(run));
            // A slow journal refresh must not publish an observation after cancellation or retirement.
            if control.is_timed_out() {
                return Err(poem_tools::ToolError::TimedOut {
                    tool_name: self.name().into(),
                });
            }
            if control.is_cancelled() {
                return Err(poem_tools::ToolError::Cancelled);
            }
            if !self.0.is_current() {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: t("cli.sessionAgentState.staleGeneration"),
                });
            }
            if any_ready || started.elapsed() >= timeout {
                let elapsed = started.elapsed().as_millis() as u64;
                let mut result = if batch {
                    serde_json::json!({
                        "scope":"native_session_agents_state_observation","session_id":self.0.session_id.as_str(),
                        "wait_for":wait_for,"timed_out":!any_ready,"elapsed_ms":elapsed,
                        "ready_agent_ids":runs.iter().filter(|run|ready(run)).map(|run|run.spec.id.as_str()).collect::<Vec<_>>(),
                        "agents":runs.iter().map(|run|serde_json::json!({"agent_id":run.spec.id.as_str(),
                            "status":run.status.as_legacy_str(),"terminal":run.is_terminal(),"ready":ready(run)})).collect::<Vec<_>>(),
                        "observation":"all requested statuses from one durable snapshot; ready means the requested state was recorded, not process liveness, output receipt or goal completion; reading changes no workers or messages"
                    })
                } else {
                    let run = runs[0];
                    serde_json::json!({
                        "scope":"native_session_agent_terminal_observation","session_id":self.0.session_id.as_str(),
                        "agent_id":ids[0].as_str(),"status":run.status.as_legacy_str(),"terminal":run.is_terminal(),"timed_out":!any_ready,
                        "elapsed_ms":elapsed,
                        "observation":"durable recorded state, not process liveness, output receipt, a mailbox notification or goal completion; observation does not change the worker"
                    })
                };
                if !batch && input.contains_key("wait_for") {
                    result["wait_for"] = serde_json::json!(wait_for);
                    result["ready"] = serde_json::json!(any_ready);
                }
                return Ok(poem_tools::ToolExecution::new(
                    poem_protocol::ToolResult::new(call.id.clone(), result.to_string(), false),
                    Vec::new(),
                ));
            }
            std::thread::sleep(
                timeout
                    .saturating_sub(started.elapsed())
                    .min(std::time::Duration::from_millis(250)),
            );
        }
    }
}

/// Bounded receipt wait for a message queued to an Agent within the caller's subtree.
pub(crate) struct WaitAgentMessageTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

impl poem_tools::Tool for WaitAgentMessageTool {
    fn name(&self) -> &str {
        "WaitAgentMessage"
    }
    fn description(&self) -> &str {
        "Wait for durable message acknowledgements from SendMessage, SendMessageToAgents or PostAgentChannel. Supply exactly one of agent_id + message_id (legacy single receipt) or messages (1..32 unique agent_id/message_id pairs). Batch wait_for=any (default) returns after any acknowledgement; all waits for every acknowledgement. Returns early with undeliverable=true when terminal targets make the requested acknowledgement impossible; this is not an acknowledgement or timeout. Every target is authorized together from the current snapshot on every observation; an invalid or inaccessible target rejects the whole call. Obtain IDs from the sending tool. An acknowledgement means the containing Agent query round completed, not understanding, a reply or task completion. timeout_ms defaults to 10000, ranges from 0 to 30000, and 0 observes immediately. Only targets in your bound subtree are visible; a child caller must remain active. This tool never exposes bodies, consumes messages or changes workers. Remote delivery receipts are not supported."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{
            "agent_id":{"type":"string","minLength":1},
            "message_id":{"type":"string","minLength":1,"maxLength":256},
            "timeout_ms":{"type":"integer","minimum":0,"maximum":30000,"default":10000},
            "messages":{"type":"array","minItems":1,"maxItems":32,"uniqueItems":true,
                "items":{"type":"object","properties":{
                    "agent_id":{"type":"string","minLength":1},
                    "message_id":{"type":"string","minLength":1,"maxLength":256}
                },"required":["agent_id","message_id"],"additionalProperties":false}},
            "wait_for":{"type":"string","enum":["any","all"],"default":"any"}
        },"oneOf":[
            {"required":["agent_id","message_id"],"not":{"anyOf":[{"required":["messages"]},{"required":["wait_for"]}]}},
            {"required":["messages"],"not":{"anyOf":[{"required":["agent_id"]},{"required":["message_id"]}]}}
        ],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        self.execute_with_control(call, &poem_tools::ToolExecutionControl::new())
    }
    fn execute_with_control(
        &self,
        call: &poem_protocol::ToolUse,
        control: &poem_tools::ToolExecutionControl,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        let invalid = |reason: &str| poem_tools::ToolError::InvalidInput {
            reason: reason.into(),
        };
        if input.keys().any(|key| {
            !matches!(
                key.as_str(),
                "agent_id" | "message_id" | "messages" | "wait_for" | "timeout_ms"
            )
        }) {
            return Err(invalid(
                "WaitAgentMessage accepts agent_id + message_id or messages, and optional batch wait_for and timeout_ms",
            ));
        }
        let batch = input.contains_key("messages");
        let parse_pair = |pair: &serde_json::Map<String, serde_json::Value>| -> Result<(AgentId, String), poem_tools::ToolError> {
            let id = pair.get("agent_id").and_then(serde_json::Value::as_str)
                .ok_or_else(|| invalid("each receipt requires agent_id:string"))?;
            let id = AgentId::new(id).map_err(|error| invalid(&error.to_string()))?;
            let message = pair.get("message_id").and_then(serde_json::Value::as_str)
                .filter(|id| !id.trim().is_empty() && id.len() <= 256)
                .ok_or_else(|| invalid("each receipt requires a non-empty message_id of at most 256 bytes"))?;
            Ok((id, message.to_string()))
        };
        let pairs = if batch {
            if input.contains_key("agent_id") || input.contains_key("message_id") {
                return Err(invalid(
                    "messages cannot be combined with agent_id or message_id",
                ));
            }
            let items = input["messages"]
                .as_array()
                .filter(|items| !items.is_empty() && items.len() <= 32)
                .ok_or_else(|| {
                    invalid("messages must contain 1 through 32 unique receipt pairs")
                })?;
            items
                .iter()
                .map(|item| {
                    let pair = item
                        .as_object()
                        .ok_or_else(|| invalid("each receipt must be an object"))?;
                    if pair
                        .keys()
                        .any(|key| !matches!(key.as_str(), "agent_id" | "message_id"))
                    {
                        return Err(invalid("each receipt accepts only agent_id and message_id"));
                    }
                    parse_pair(pair)
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            if input.contains_key("wait_for") {
                return Err(invalid("wait_for is only supported with messages"));
            }
            vec![parse_pair(&input)?]
        };
        if pairs
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != pairs.len()
        {
            return Err(invalid(
                "messages must not contain duplicate agent_id/message_id pairs",
            ));
        }
        let wait_for = input
            .get("wait_for")
            .map(|value| {
                value
                    .as_str()
                    .filter(|value| matches!(*value, "any" | "all"))
                    .ok_or_else(|| invalid("wait_for must be any or all"))
            })
            .transpose()?
            .unwrap_or("any");
        let timeout_ms = input
            .get("timeout_ms")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|value| *value <= 30_000)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason:
                            "WaitAgentMessage timeout_ms must be an integer from 0 through 30000"
                                .into(),
                    })
            })
            .transpose()?
            .unwrap_or(10_000);
        let timeout = std::time::Duration::from_millis(timeout_ms);
        let started = std::time::Instant::now();
        loop {
            if control.is_timed_out() {
                return Err(poem_tools::ToolError::TimedOut {
                    tool_name: self.name().into(),
                });
            }
            if control.is_cancelled() {
                return Err(poem_tools::ToolError::Cancelled);
            }
            if !self.0.is_current() {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: t("cli.sessionAgentState.staleGeneration"),
                });
            }
            // Capture before reading durable state: an ack between the read and wait
            // changes this revision, so the condition variable cannot lose the wake.
            let receipt_revision = self.0.control_plane.receipt_revision();
            // Authorization and receipt must describe the same current tree.
            // An initial check cannot authorize a long wait after revocation.
            let snapshot = self.0.supervisor.snapshot().map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
            let visible = self.1.visible_ids_in_snapshot(&snapshot);
            if pairs.iter().any(|(id, _)| !visible.contains(id)) {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: t("cli.sessionAgentState.notRegisteredInConversation"),
                });
            }
            let receipts = pairs
                .iter()
                .map(|(id, message_id)| {
                    snapshot
                        .runs
                        .iter()
                        .find(|run| run.spec.id == *id)
                        .and_then(|run| {
                            run.pending_message_history
                                .iter()
                                .find(|record| record.message_id == *message_id)
                                .map(|receipt| (id, run, receipt))
                        })
                        .ok_or_else(|| {
                            invalid("a message_id is not recorded for its requested Agent")
                        })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let acknowledged_count = receipts
                .iter()
                .filter(|(_, _, receipt)| receipt.acked_at_ms.is_some())
                .count();
            let ready = if wait_for == "all" {
                acknowledged_count == receipts.len()
            } else {
                acknowledged_count > 0
            };
            let undeliverable_count = receipts
                .iter()
                .filter(|(_, run, receipt)| run.is_terminal() && receipt.acked_at_ms.is_none())
                .count();
            let undeliverable = !ready
                && if wait_for == "all" {
                    undeliverable_count > 0
                } else {
                    undeliverable_count == receipts.len()
                };
            if control.is_timed_out() {
                return Err(poem_tools::ToolError::TimedOut {
                    tool_name: self.name().into(),
                });
            }
            if control.is_cancelled() {
                return Err(poem_tools::ToolError::Cancelled);
            }
            if !self.0.is_current() {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: t("cli.sessionAgentState.staleGeneration"),
                });
            }
            if ready || undeliverable || started.elapsed() >= timeout {
                let elapsed = started.elapsed().as_millis() as u64;
                let receipt_json =
                    |id: &AgentId,
                     run: &poem_agent::agent::AgentRun,
                     receipt: &poem_agent::agent::PendingAgentMessageRecord| {
                        serde_json::json!({
                            "agent_id":id.as_str(), "message_id":receipt.message_id,
                            "status":if receipt.acked_at_ms.is_some() { "acknowledged" } else if receipt.leased_at_ms.is_some() { "processing" } else { "queued" },
                            "acknowledged":receipt.acked_at_ms.is_some(),
                            "delivery_attempts":receipt.delivery_attempts,
                            "queued_at_ms":receipt.queued_at_ms, "leased_at_ms":receipt.leased_at_ms, "acked_at_ms":receipt.acked_at_ms,
                            "target_status":run.status.as_legacy_str(), "undeliverable":run.is_terminal() && receipt.acked_at_ms.is_none()
                        })
                    };
                let result = if batch {
                    serde_json::json!({
                        "scope":"native_agent_message_receipts", "session_id":self.0.session_id.as_str(),
                        "wait_for":wait_for, "timed_out":!ready && !undeliverable, "elapsed_ms":elapsed,
                        "undeliverable":undeliverable,
                        "acknowledged_count":acknowledged_count, "all_acknowledged":acknowledged_count == receipts.len(),
                        "receipts":receipts.iter().map(|(id, run, receipt)| receipt_json(id, run, receipt)).collect::<Vec<_>>(),
                        "observation":"all requested receipts from one durable snapshot; processing means leased for a query, acknowledgement follows its completion, not semantic understanding, a reply or task completion; terminal targets with unacknowledged messages require explicit recovery or a new task; reading changes no workers or messages"
                    })
                } else {
                    let mut result = receipt_json(receipts[0].0, receipts[0].1, receipts[0].2);
                    result["scope"] = serde_json::json!("native_agent_message_receipt");
                    result["session_id"] = serde_json::json!(self.0.session_id.as_str());
                    result["timed_out"] = serde_json::json!(!ready && !undeliverable);
                    result["elapsed_ms"] = serde_json::json!(elapsed);
                    result["observation"] = serde_json::json!(
                        "durable queue receipt only; processing means leased for a query, acknowledgement follows its completion and does not prove semantic understanding or a reply; a terminal target cannot acknowledge outstanding messages without explicit recovery or a new task"
                    );
                    result
                };
                return Ok(poem_tools::ToolExecution::new(
                    poem_protocol::ToolResult::new(call.id.clone(), result.to_string(), false),
                    Vec::new(),
                ));
            }
            // Local worker acks wake immediately. Bounded rechecks still observe a
            // durable commit made by another process, where this process cannot receive
            // an in-memory notification.
            self.0.control_plane.wait_for_receipt_change(
                receipt_revision,
                timeout
                    .saturating_sub(started.elapsed())
                    .min(std::time::Duration::from_millis(100)),
            );
        }
    }
}

/// Atomically send the same message to every active Agent in the caller's visible subtree.
pub(crate) struct SendMessageToAgentsTool(
    pub(crate) SessionAgentHandles,
    pub(crate) AgentToolScope,
);

// Old fan-out IDs included the original recipient set. Recover that set from
// each message's first validated journal sequence, never from today's members.
fn legacy_fanout_acceptance(
    handles: &SessionAgentHandles,
    scope: &AgentToolScope,
    call: &poem_protocol::ToolUse,
    content: &str,
    visible: &std::collections::BTreeSet<AgentId>,
) -> Result<Option<Vec<poem_agent::PendingAgentMessageInput>>, poem_tools::ToolError> {
    let (snapshot, sequences) = handles
        .supervisor
        .snapshot_with_pending_message_sequences()
        .map_err(|error| poem_tools::ToolError::InvalidInput {
            reason: error.to_string(),
        })?;
    let mut batches = BTreeMap::<u64, BTreeMap<AgentId, String>>::new();
    for run in &snapshot.runs {
        for record in run.pending_message_history.iter().filter(|record| {
            record.message_id.starts_with("send-message-fanout:") && record.content == content
        }) {
            let sequence = sequences
                .get(&run.spec.id)
                .and_then(|ids| ids.get(&record.message_id))
                .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                    reason: "legacy broadcast has no verified journal order".into(),
                })?;
            batches
                .entry(*sequence)
                .or_default()
                .insert(run.spec.id.clone(), record.message_id.clone());
        }
    }
    use sha2::{Digest, Sha256};
    let mut accepted = None;
    for recipients in batches
        .into_values()
        .filter(|recipients| !recipients.is_empty() && recipients.len() <= 32)
    {
        let mut hash = Sha256::new();
        hash.update(b"poem.send-message-fanout.v1\0");
        hash.update(
            scope
                .caller
                .as_ref()
                .map_or("main", AgentId::as_str)
                .as_bytes(),
        );
        hash.update(b"\0");
        hash.update(call.id.as_str().as_bytes());
        hash.update(b"\0");
        hash.update(content.as_bytes());
        hash.update(b"\0recipients\0");
        for id in recipients.keys() {
            hash.update(id.as_str().as_bytes());
            hash.update(b"\0");
        }
        let digest = format!("{:x}", hash.finalize());
        let matches = recipients.iter().all(|(id, message_id)| {
            let mut hash = Sha256::new();
            hash.update(b"poem.send-message-fanout-recipient.v1\0");
            hash.update(digest.as_bytes());
            hash.update(b"\0");
            hash.update(id.as_str().as_bytes());
            *message_id == format!("send-message-fanout:{}:{:x}", id.as_str(), hash.finalize())
        });
        if !matches {
            continue;
        }
        if recipients.keys().any(|id| !visible.contains(id)) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "broadcast acceptance is outside the caller's subtree".into(),
            });
        }
        let event = handles
            .supervisor
            .committed_event_state(&format!("send-message-fanout-event:{digest}"))
            .map_err(|error| poem_tools::ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        let original = event
            .filter(|(kind, _)| kind == "agent_control_pending_batch")
            .map(|(_, snapshot)| snapshot)
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "legacy broadcast has no matching durable acceptance".into(),
            })?;
        if recipients.iter().any(|(id, message_id)| {
            !original.runs.iter().any(|run| {
                &run.spec.id == id
                    && run.control_message_ids.contains(message_id)
                    && run
                        .pending_message_history
                        .iter()
                        .any(|record| &record.message_id == message_id && record.content == content)
            })
        }) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "legacy broadcast receipts differ from original acceptance".into(),
            });
        }
        if accepted.is_some() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "legacy broadcast invocation has multiple acceptances; use a new call ID"
                    .into(),
            });
        }
        accepted = Some(
            recipients
                .into_iter()
                .map(|(to, message_id)| poem_agent::PendingAgentMessageInput {
                    to,
                    message_id,
                    content: content.into(),
                })
                .collect(),
        );
    }
    Ok(accepted)
}

impl SendMessageToAgentsTool {
    fn acceptance(
        &self,
        call: &poem_protocol::ToolUse,
        recipients: Vec<poem_agent::PendingAgentMessageInput>,
    ) -> poem_tools::ToolExecution {
        let receipts = recipients.into_iter().map(|recipient| serde_json::json!({
            "agent_id": recipient.to.as_str(), "message_id": recipient.message_id, "status": "queued"
        })).collect::<Vec<_>>();
        poem_tools::ToolExecution::new(poem_protocol::ToolResult::new(call.id.clone(), serde_json::json!({
            "scope":"native_agent_subtree_fanout", "session_id":self.0.session_id.as_str(), "queued_count":receipts.len(), "recipients":receipts,
            "observation":"atomic durable queue acceptance; use each message_id with WaitAgentMessage; acknowledgement does not prove semantic understanding or reply"
        }).to_string(), false), Vec::new())
    }
}

impl poem_tools::Tool for SendMessageToAgentsTool {
    fn name(&self) -> &str {
        "SendMessageToAgents"
    }
    fn description(&self) -> &str {
        "Atomically queue one text message to every currently active Agent in your bound subtree (or all active session Agents from the main conversation). First acceptance fixes the recipient set; retrying the same tool call returns its original receipts even after Agents join or finish, without requeuing or waking them. Changing message input on a successful new invocation is rejected; legacy records are recovered when provable. Existing mailbox messages are unchanged. Use WaitAgentMessage to observe each durable acknowledgement; it means that Agent completed a resume query round, not understanding or reply. Maximum fan-out is 32 recipients; use SendMessage for individual recipients. Requires permission."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{
            "message":{"type":"string","minLength":1,"maxLength":32768}
        },"required":["message"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input.keys().any(|key| key != "message") {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "SendMessageToAgents accepts only message".into(),
            });
        }
        let message = input
            .get("message")
            .and_then(serde_json::Value::as_str)
            .filter(|message| {
                !message.trim().is_empty()
                    && message.len() <= poem_tools::additional_tools::SEND_MESSAGE_MAX_TEXT_BYTES
            })
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "message must contain 1..=32768 UTF-8 bytes".into(),
            })?;
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        let visible = self
            .1
            .visible_ids(&self.0)
            .map_err(|reason| poem_tools::ToolError::InvalidInput { reason })?;
        let snapshot =
            self.0
                .supervisor
                .snapshot()
                .map_err(|error| poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
        if let Some(caller) = &self.1.caller {
            if !snapshot
                .runs
                .iter()
                .any(|run| &run.spec.id == caller && !run.is_terminal())
            {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: "only an active caller Agent can broadcast to its subtree".into(),
                });
            }
        }
        use sha2::{Digest, Sha256};
        let mut batch_hash = Sha256::new();
        batch_hash.update(b"poem.send-message-fanout.v2\0");
        batch_hash.update([u8::from(self.1.caller.is_some())]);
        for part in [
            self.1.caller.as_ref().map_or("main", AgentId::as_str),
            call.id.as_str(),
        ] {
            batch_hash.update((part.len() as u64).to_le_bytes());
            batch_hash.update(part.as_bytes());
        }
        let event_id = format!("send-message-fanout-event-v2:{:x}", batch_hash.finalize());
        // New invocations take precedence over legacy evidence. Old journals
        // need the slower grouped-history lookup only when V1 receipts exist.
        if snapshot.runs.iter().any(|run| {
            run.pending_message_history
                .iter()
                .any(|record| record.message_id.starts_with("send-message-fanout:"))
        }) && self
            .0
            .supervisor
            .committed_event_state(&event_id)
            .map_err(|error| poem_tools::ToolError::InvalidInput {
                reason: error.to_string(),
            })?
            .is_none()
        {
            if let Some(recipients) =
                legacy_fanout_acceptance(&self.0, &self.1, call, message, &visible)?
            {
                return Ok(self.acceptance(call, recipients));
            }
        }
        let recipients = self
            .0
            .control_plane
            .queue_subtree_message(event_id, self.1.caller.as_ref(), message)
            .map_err(|error| poem_tools::ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        Ok(self.acceptance(call, recipients))
    }
}

/// Read the channel topics and memberships visible to this conversation/Agent.
pub(crate) struct ListAgentChannelsTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

/// Shared native/MCP catalog: transport adapters must not fork channel ACL,
/// storage, schema or delivery behavior.
pub(crate) fn agent_channel_tools(
    handles: SessionAgentHandles,
    scope: AgentToolScope,
) -> Vec<Box<dyn poem_tools::Tool + Send + Sync>> {
    vec![
        Box::new(ListAgentChannelsTool(handles.clone(), scope.clone())),
        Box::new(CreateAgentChannelTool(handles.clone(), scope.clone())),
        Box::new(UpsertAgentChannelTool(handles.clone(), scope.clone())),
        Box::new(SubscribeAgentChannelTool(handles.clone(), scope.clone())),
        Box::new(UnsubscribeAgentChannelTool(handles.clone(), scope.clone())),
        Box::new(SetAgentChannelSubscriptionsTool(
            handles.clone(),
            scope.clone(),
        )),
        Box::new(PostAgentChannelTool(handles.clone(), scope.clone())),
        Box::new(ReadAgentChannelTool(handles, scope)),
    ]
}

fn channel_creator(metadata: &poem_agent::AgentChannelMetadata) -> serde_json::Value {
    if metadata.created_at_ms.is_none() {
        serde_json::Value::Null
    } else if let Some(id) = &metadata.created_by {
        serde_json::json!({"kind":"agent","agent_id":id.as_str()})
    } else {
        serde_json::json!({"kind":"main"})
    }
}

impl poem_tools::Tool for ListAgentChannelsTool {
    fn name(&self) -> &str {
        "ListAgentChannels"
    }
    fn description(&self) -> &str {
        "List durable Agent channels, active members and former members proven by persistent channel registration or retained posts. Empty registered channels remain discoverable to the main conversation. A child Agent sees channels used by itself or its descendants; current or former membership lets it see the other members of that channel. Archived channels remain discoverable after members unsubscribe or terminate. Explicit notification_subscriptions are shown only for yourself and your descendants; absent settings mean legacy all-post delivery. Returns no message bodies or prompts."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{},"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if !input.is_empty() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "ListAgentChannels accepts no arguments".into(),
            });
        }
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        let snapshot =
            self.0
                .supervisor
                .snapshot()
                .map_err(|error| poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
        let visible = self.1.visible_ids_in_snapshot(&snapshot);
        let caller_is_member = self
            .1
            .caller
            .as_ref()
            .and_then(|caller| snapshot.runs.iter().find(|run| &run.spec.id == caller))
            .map(|run| {
                agent_channel_topics_with_history(
                    run,
                    &snapshot.channel_archive_posts,
                    &snapshot.channel_registry,
                )
            })
            .unwrap_or_default();
        let mut members = std::collections::BTreeMap::<String, (Vec<String>, Vec<String>)>::new();
        for run in snapshot.runs {
            let active = !run.is_terminal();
            let in_scope =
                visible.contains(&run.spec.id) || self.1.caller.as_ref() == Some(&run.spec.id);
            let topics = agent_channel_topics_with_history(
                &run,
                &snapshot.channel_archive_posts,
                &snapshot.channel_registry,
            );
            for topic in topics {
                if in_scope || caller_is_member.contains(&topic) {
                    let current_member = run
                        .spec
                        .subscriptions
                        .iter()
                        .any(|subscription| subscription == &topic);
                    let entry = members.entry(topic).or_default();
                    if !entry.1.contains(&run.spec.id.as_str().to_string()) {
                        entry.1.push(run.spec.id.as_str().to_string());
                    }
                    if active {
                        if current_member && !entry.0.contains(&run.spec.id.as_str().to_string()) {
                            entry.0.push(run.spec.id.as_str().to_string());
                        }
                    }
                }
            }
        }
        // Registered empty channels and reader history survive removal of all
        // active subscriptions, including before the channel's first post.
        for (topic, readers) in snapshot
            .channel_registry
            .iter()
            .map(|(topic, metadata)| (topic, &metadata.member_ids))
            .chain(
                snapshot
                    .channel_archive_posts
                    .iter()
                    .map(|post| (&post.topic, &post.member_ids)),
            )
        {
            let in_scope = self.1.caller.is_none()
                || caller_is_member.contains(topic)
                || readers.iter().any(|id| visible.contains(id));
            if in_scope {
                let entry = members.entry(topic.clone()).or_default();
                for id in readers {
                    if self.1.caller.is_some()
                        && !caller_is_member.contains(topic)
                        && !visible.contains(id)
                    {
                        continue;
                    }
                    if !entry.1.iter().any(|existing| existing == id.as_str()) {
                        entry.1.push(id.as_str().to_string());
                    }
                }
            }
        }
        let channels = members.into_iter().map(|(topic, (mut agent_ids, mut historical_agent_ids))| {
            agent_ids.sort();
            historical_agent_ids.sort();
            let active_member_count = agent_ids.len();
            let mut channel=serde_json::json!({
                "channel_id":topic,
                "member_count":active_member_count,
                "agent_ids":agent_ids,
                "active_member_count":active_member_count,
                "historical_member_count":historical_agent_ids.len(),
                "historical_agent_ids":historical_agent_ids,
                "archived":active_member_count == 0
            });
            if let Some(metadata)=snapshot.channel_registry.get(&topic) {
                let notification_subscriptions=metadata.notification_subscriptions.iter()
                    .filter(|(id,_)|self.1.caller.is_none() || self.1.caller.as_ref()==Some(*id) || visible.contains(*id))
                    .map(|(id,settings)|serde_json::json!({"agent_id":id.as_str(),"mode":"independent","channel_posts":settings.channel_posts,"thread_roots":settings.thread_roots})).collect::<Vec<_>>();
                if !notification_subscriptions.is_empty() {channel["notification_subscriptions"]=serde_json::json!(notification_subscriptions);}
                if let Some(description)=&metadata.description {channel["description"]=serde_json::json!(description);}
                if let Some(time)=metadata.created_at_ms {
                    channel["created_at_ms"]=serde_json::json!(time);
                    channel["created_by"]=channel_creator(metadata);
                }
            }
            channel
        }).collect::<Vec<_>>();
        Ok(poem_tools::ToolExecution::new(poem_protocol::ToolResult::new(call.id.clone(), serde_json::json!({
            "scope":"native_durable_agent_channels","session_id":self.0.session_id.as_str(),"count":channels.len(),"channels":channels,
            "observation":"durable AgentSpec subscriptions and validated historical post copies identify active/former members; archived marks channels with no active members; no historical posts or message bodies"
        }).to_string(), false), Vec::new()))
    }
}

/// Create a named, durable topic channel and enroll a bounded initial member set.
pub(crate) struct CreateAgentChannelTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

impl poem_tools::Tool for CreateAgentChannelTool {
    fn name(&self) -> &str {
        "CreateAgentChannel"
    }
    fn description(&self) -> &str {
        "Create a durable Agent channel with an optional set of active Agent members. A child Agent can enroll only itself and its descendants; the main conversation can enroll any active Agent in this session. The caller Agent is automatically enrolled. The main conversation may create a channel with no Agents; it remains discoverable and supports silent posts. Channel names are lowercase ASCII slugs with at most 128 characters. Long names receive a shortened, collision-resistant channel_id; always use the returned channel_id for later operations."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"name":{"type":"string","minLength":1,"maxLength":128,"pattern":"^[a-z0-9_-]+$"},"agent_ids":{"type":"array","items":{"type":"string","minLength":1},"maxItems":32}},"required":["name"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input
            .keys()
            .any(|key| !matches!(key.as_str(), "name" | "agent_ids"))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "CreateAgentChannel accepts name and optional agent_ids".into(),
            });
        }
        let name = input
            .get("name")
            .and_then(serde_json::Value::as_str)
            .filter(|name| {
                !name.is_empty()
                    && name.len() <= 128
                    && name.bytes().all(|byte| {
                        byte.is_ascii_lowercase()
                            || byte.is_ascii_digit()
                            || matches!(byte, b'_' | b'-')
                    })
            })
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "name must be a lowercase slug of at most 128 ASCII characters".into(),
            })?;
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        let visible = self
            .1
            .visible_ids(&self.0)
            .map_err(|reason| poem_tools::ToolError::InvalidInput { reason })?;
        let mut members = Vec::new();
        if let Some(caller) = &self.1.caller {
            members.push(caller.clone());
        }
        if let Some(values) = input.get("agent_ids") {
            let values = values
                .as_array()
                .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                    reason: "agent_ids must be an array".into(),
                })?;
            if values.len() > 32 {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: "a channel accepts at most 32 explicit members".into(),
                });
            }
            for value in values {
                let value = value
                    .as_str()
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "agent_ids entries must be strings".into(),
                    })?;
                let id = AgentId::new(value.to_string()).map_err(|error| {
                    poem_tools::ToolError::InvalidInput {
                        reason: error.to_string(),
                    }
                })?;
                if self.1.caller.is_some() && !visible.contains(&id) {
                    return Err(poem_tools::ToolError::InvalidInput {
                        reason: "channel member is outside the caller's subtree".into(),
                    });
                }
                if !members.contains(&id) {
                    members.push(id);
                }
            }
        }
        if members.len() > 33 {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "a channel accepts at most 33 members".into(),
            });
        }
        members.sort();
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"poem.agent-channel-create.v1\0");
        hash.update(
            self.1
                .caller
                .as_ref()
                .map_or("main", AgentId::as_str)
                .as_bytes(),
        );
        hash.update(b"\0");
        hash.update(call.id.as_str().as_bytes());
        hash.update(b"\0");
        hash.update(name.as_bytes());
        for member in &members {
            hash.update(b"\0");
            hash.update(member.as_str().as_bytes());
        }
        let digest = format!("{:x}", hash.finalize());
        // Preserve existing identifiers for short names and hash the entire input
        // before truncating the readable suffix (64-byte durable topic limit).
        let channel_id = format!("channel-{}-{}", &digest[..24], &name[..name.len().min(31)]);
        self.0
            .control_plane
            .create_topic_as(
                format!("channel-create-event:{digest}"),
                members.clone(),
                channel_id.clone(),
                self.1.caller.as_ref(),
            )
            .map_err(|error| poem_tools::ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        Ok(poem_tools::ToolExecution::new(poem_protocol::ToolResult::new(call.id.clone(),serde_json::json!({"scope":"native_durable_agent_channel","session_id":self.0.session_id.as_str(),"channel_id":channel_id,"name":name,"member_count":members.len(),"agent_ids":members.iter().map(AgentId::as_str).collect::<Vec<_>>(),"created":true}).to_string(),false),Vec::new()))
    }
}

/// Set a channel's purpose without publishing, enrolling or notifying Agents.
pub(crate) struct UpsertAgentChannelTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

impl poem_tools::Tool for UpsertAgentChannelTool {
    fn name(&self) -> &str {
        "UpsertAgentChannel"
    }
    fn description(&self) -> &str {
        "Create an empty durable channel or replace only its description (maximum 512 UTF-8 bytes; empty text clears its displayed purpose). The main conversation may create or update any channel. A child Agent must be a current active subscriber and may only update an existing channel. Does not subscribe, publish, wake Agents, change posts or replace creation metadata. Retries of the same tool call return original acceptance without overwriting newer updates; changing channel or description on that call is rejected. ListAgentChannels shows the current description."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"channel_id":{"type":"string","minLength":1,"maxLength":64},"description":{"type":"string","maxLength":512}},"required":["channel_id","description"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input
            .keys()
            .any(|key| !matches!(key.as_str(), "channel_id" | "description"))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "UpsertAgentChannel accepts channel_id and description".into(),
            });
        }
        let topic = input
            .get("channel_id")
            .and_then(serde_json::Value::as_str)
            .filter(|topic| valid_channel_id(topic))
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "invalid channel_id".into(),
            })?;
        let description = input
            .get("description")
            .and_then(serde_json::Value::as_str)
            .filter(|description| description.len() <= 512)
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "description must be a string of at most 512 UTF-8 bytes".into(),
            })?;
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"poem.agent-channel-upsert.v1\0");
        hash.update([u8::from(self.1.caller.is_some())]);
        for part in [
            self.1.caller.as_ref().map_or("main", AgentId::as_str),
            call.id.as_str(),
        ] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        let event = format!("agent-channel-upsert:{:x}", hash.finalize());
        let metadata = self
            .0
            .control_plane
            .upsert_topic_description(event, topic, self.1.caller.as_ref(), description)
            .map_err(|error| poem_tools::ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        Ok(poem_tools::ToolExecution::new(poem_protocol::ToolResult::new(call.id.clone(),serde_json::json!({
            "scope":"native_durable_agent_channel","session_id":self.0.session_id.as_str(),"channel_id":topic,
            "description":metadata.description,"created_at_ms":metadata.created_at_ms,"created_by":channel_creator(&metadata),
            "status":"stored","observation":"original durable description acceptance; no messages, notifications or subscription changes; use ListAgentChannels for current metadata after later updates"
        }).to_string(),false),Vec::new()))
    }
}

/// Subscribe the caller (or an Agent in its managed subtree) to a durable topic.
pub(crate) struct SubscribeAgentChannelTool(
    pub(crate) SessionAgentHandles,
    pub(crate) AgentToolScope,
);

impl poem_tools::Tool for SubscribeAgentChannelTool {
    fn name(&self) -> &str {
        "SubscribeAgentChannel"
    }
    fn description(&self) -> &str {
        "Persist an Agent's membership in a topic channel. The main conversation must name an active agent_id. A child Agent may subscribe itself or manage subscriptions for its descendants; a child may join an existing topic only when that topic has current or historical membership in an ancestor or its own subtree. A previous durable post proves historical membership; unrelated Agents cannot join an archived topic by guessing its id. Topics are lowercase identifiers of at most 64 ASCII letters, digits, dots, underscores or hyphens."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"channel_id":{"type":"string","minLength":1,"maxLength":64},"agent_id":{"type":"string","minLength":1}},"required":["channel_id"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input
            .keys()
            .any(|key| !matches!(key.as_str(), "channel_id" | "agent_id"))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "SubscribeAgentChannel accepts channel_id and optional agent_id".into(),
            });
        }
        let topic = input
            .get("channel_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "channel_id is required".into(),
            })?
            .to_string();
        if !valid_channel_id(&topic) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "invalid channel_id".into(),
            });
        }
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        let visible = self
            .1
            .visible_ids(&self.0)
            .map_err(|reason| poem_tools::ToolError::InvalidInput { reason })?;
        let target = match input.get("agent_id").and_then(serde_json::Value::as_str) {
            Some(value) => AgentId::new(value.to_string()).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?,
            None => self
                .1
                .caller
                .clone()
                .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                    reason: "main conversation must provide agent_id".into(),
                })?,
        };
        let is_self = self.1.caller.as_ref() == Some(&target);
        if self.1.caller.is_some() && !is_self && !visible.contains(&target) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "Agent channel membership is outside the caller's subtree".into(),
            });
        }
        if is_self {
            let snapshot = self.0.supervisor.snapshot().map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
            let own_run = snapshot
                .runs
                .iter()
                .find(|run| run.spec.id == target)
                .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                    reason: "Agent is not registered in this conversation".into(),
                })?;
            let has_historical_membership = |run: &poem_agent::agent::AgentRun| {
                agent_channel_topics_with_history(
                    run,
                    &snapshot.channel_archive_posts,
                    &snapshot.channel_registry,
                )
                .contains(&topic)
            };
            let already_member =
                own_run.spec.subscriptions.contains(&topic) || has_historical_membership(own_run);
            let global_topic_exists = snapshot.channel_registry.contains_key(&topic)
                || snapshot.runs.iter().any(|run| {
                    run.spec.subscriptions.contains(&topic) || has_historical_membership(run)
                });
            let mut ancestor = own_run.control_parent.clone();
            let mut invited = false;
            while let Some(id) = ancestor {
                let Some(run) = snapshot.runs.iter().find(|run| run.spec.id == id) else {
                    break;
                };
                invited |=
                    run.spec.subscriptions.contains(&topic) || has_historical_membership(run);
                ancestor = run.control_parent.clone();
            }
            let subtree_invite = self
                .0
                .control_plane
                .list_descendants(Some(&target))
                .map_err(|error| poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                })?
                .iter()
                .any(|descendant| {
                    snapshot
                        .runs
                        .iter()
                        .find(|run| run.spec.id == descendant.id)
                        .is_some_and(|run| {
                            run.spec.subscriptions.contains(&topic)
                                || has_historical_membership(run)
                        })
                });
            if !already_member && global_topic_exists && !invited && !subtree_invite {
                return Err(poem_tools::ToolError::InvalidInput { reason: "joining a channel requires an invitation from an ancestor or a member in your subtree".into() });
            }
        }
        let changed = self
            .0
            .control_plane
            .subscribe_topic(
                format!(
                    "channel-subscribe:{}:{}:{}",
                    call.id.as_str(),
                    target.as_str(),
                    topic
                ),
                &target,
                topic.clone(),
            )
            .map_err(|error| poem_tools::ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        Ok(poem_tools::ToolExecution::new(poem_protocol::ToolResult::new(call.id.clone(), serde_json::json!({"scope":"native_durable_agent_channel","session_id":self.0.session_id.as_str(),"topic":topic,"agent_id":target.as_str(),"subscribed":true,"changed":changed}).to_string(),false),Vec::new()))
    }
}

/// Remove an Agent's membership without deleting messages already queued for it.
pub(crate) struct UnsubscribeAgentChannelTool(
    pub(crate) SessionAgentHandles,
    pub(crate) AgentToolScope,
);

impl poem_tools::Tool for UnsubscribeAgentChannelTool {
    fn name(&self) -> &str {
        "UnsubscribeAgentChannel"
    }
    fn description(&self) -> &str {
        "Remove a durable Agent topic subscription. The main conversation must name an active agent_id; a child may unsubscribe itself or an Agent in its own subtree. Already queued messages remain in the Agent mailbox."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"channel_id":{"type":"string","minLength":1,"maxLength":64},"agent_id":{"type":"string","minLength":1}},"required":["channel_id"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input
            .keys()
            .any(|key| !matches!(key.as_str(), "channel_id" | "agent_id"))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "UnsubscribeAgentChannel accepts channel_id and optional agent_id".into(),
            });
        }
        let topic = input
            .get("channel_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "channel_id is required".into(),
            })?
            .to_string();
        if !valid_channel_id(&topic) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "invalid channel_id".into(),
            });
        }
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        let visible = self
            .1
            .visible_ids(&self.0)
            .map_err(|reason| poem_tools::ToolError::InvalidInput { reason })?;
        let target = match input.get("agent_id").and_then(serde_json::Value::as_str) {
            Some(value) => AgentId::new(value.to_string()).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?,
            None => self
                .1
                .caller
                .clone()
                .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                    reason: "main conversation must provide agent_id".into(),
                })?,
        };
        if self.1.caller.is_some()
            && self.1.caller.as_ref() != Some(&target)
            && !visible.contains(&target)
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "Agent channel membership is outside the caller's subtree".into(),
            });
        }
        let changed = self
            .0
            .control_plane
            .unsubscribe_topic(
                format!(
                    "channel-unsubscribe:{}:{}:{}",
                    call.id.as_str(),
                    target.as_str(),
                    topic
                ),
                &target,
                &topic,
            )
            .map_err(|error| poem_tools::ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        Ok(poem_tools::ToolExecution::new(poem_protocol::ToolResult::new(call.id.clone(),serde_json::json!({"scope":"native_durable_agent_channel","session_id":self.0.session_id.as_str(),"topic":topic,"agent_id":target.as_str(),"subscribed":false,"changed":changed}).to_string(),false),Vec::new()))
    }
}

/// Explicit notification choices, separate from membership and read permission.
pub(crate) struct SetAgentChannelSubscriptionsTool(
    pub(crate) SessionAgentHandles,
    pub(crate) AgentToolScope,
);

impl poem_tools::Tool for SetAgentChannelSubscriptionsTool {
    fn name(&self) -> &str {
        "SetAgentChannelSubscriptions"
    }
    fn description(&self) -> &str {
        "Replace an active channel member's notification subscriptions. Independent mode requires channel_posts (new root discussions) and thread_roots (at most 128 existing discussion roots, for all nested replies). The two choices are independent: subscribe only to selected discussions, only to new discussions, both, or neither. This never changes channel membership, read/post permissions or existing queued messages, and posting never implicitly subscribes you. Main must provide agent_id; child defaults to itself and may manage only itself or descendants. Use mode=legacy without channel_posts/thread_roots to restore the original all-post notifications. Leaving the channel still stops all notifications; rejoining preserves your explicit settings. ListAgentChannels reports explicit settings for yourself/your descendants. Retries return original accepted settings; changed input is rejected, and replay does not overwrite later settings."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"channel_id":{"type":"string","minLength":1,"maxLength":64},"agent_id":{"type":"string","minLength":1},"mode":{"type":"string","enum":["independent","legacy"]},"channel_posts":{"type":"boolean"},"thread_roots":{"type":"array","maxItems":128,"uniqueItems":true,"items":{"type":"string","minLength":64,"maxLength":64}}},"required":["channel_id"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let invalid = |reason: &str| poem_tools::ToolError::InvalidInput {
            reason: reason.into(),
        };
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| invalid(&error.to_string()))?;
        if input.keys().any(|key| {
            !matches!(
                key.as_str(),
                "channel_id" | "agent_id" | "mode" | "channel_posts" | "thread_roots"
            )
        }) {
            return Err(invalid("unknown channel subscription argument"));
        }
        let topic = input
            .get("channel_id")
            .and_then(serde_json::Value::as_str)
            .filter(|topic| valid_channel_id(topic))
            .ok_or_else(|| invalid("channel_id is required and must be valid"))?;
        let target = match input.get("agent_id") {
            Some(value) => AgentId::new(
                value
                    .as_str()
                    .ok_or_else(|| invalid("agent_id must be a string"))?,
            )
            .map_err(|error| invalid(&error.to_string()))?,
            None => self
                .1
                .caller
                .clone()
                .ok_or_else(|| invalid("main conversation must provide agent_id"))?,
        };
        let mode = input
            .get("mode")
            .map(|value| {
                value
                    .as_str()
                    .filter(|mode| matches!(*mode, "independent" | "legacy"))
                    .ok_or_else(|| invalid("mode must be independent or legacy"))
            })
            .transpose()?
            .unwrap_or("independent");
        let settings = if mode == "legacy" {
            if input.contains_key("channel_posts") || input.contains_key("thread_roots") {
                return Err(invalid(
                    "legacy mode cannot include channel_posts or thread_roots",
                ));
            }
            None
        } else {
            let channel_posts = input
                .get("channel_posts")
                .and_then(serde_json::Value::as_bool)
                .ok_or_else(|| invalid("independent mode requires boolean channel_posts"))?;
            let roots = input
                .get("thread_roots")
                .and_then(serde_json::Value::as_array)
                .filter(|roots| roots.len() <= 128)
                .ok_or_else(|| invalid("independent mode requires at most 128 thread_roots"))?;
            let mut thread_roots = std::collections::BTreeSet::new();
            for root in roots {
                let root = root
                    .as_str()
                    .filter(|root| {
                        root.len() == 64 && root.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                    .ok_or_else(|| {
                        invalid("thread_roots must contain valid 64-character discussion root IDs")
                    })?;
                if !thread_roots.insert(root.to_string()) {
                    return Err(invalid("thread_roots cannot contain duplicates"));
                }
            }
            Some(poem_agent::AgentChannelSubscriptions {
                channel_posts,
                thread_roots,
            })
        };
        if !self.0.is_current() {
            return Err(invalid(&t("cli.sessionAgentState.staleGeneration")));
        }
        // Validate identity with the same trusted context used by the other tools;
        // the control plane repeats target authorization under the journal lock.
        self.1
            .visible_ids(&self.0)
            .map_err(|reason| invalid(&reason))?;
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(b"poem.agent-channel-subscriptions.v1\0");
        hash.update([u8::from(self.1.caller.is_some())]);
        for part in [
            self.1.caller.as_ref().map_or("main", AgentId::as_str),
            call.id.as_str(),
        ] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        let accepted = self
            .0
            .control_plane
            .set_topic_subscriptions(
                format!("channel-subscriptions:{:x}", hash.finalize()),
                self.1.caller.as_ref(),
                &target,
                topic,
                settings,
            )
            .map_err(|error| invalid(&error.to_string()))?;
        let mut result = serde_json::json!({"scope":"native_durable_agent_channel_subscriptions","channel_id":topic,"agent_id":target.as_str(),"mode":if accepted.is_some(){"independent"}else{"legacy"},"membership_changed":false,
            "observation":"original accepted notification choices; retry does not overwrite subsequent settings; does not consume or retract existing messages, change membership or grant read access"});
        if let Some(settings) = accepted {
            result["channel_posts"] = serde_json::json!(settings.channel_posts);
            result["thread_roots"] = serde_json::json!(settings.thread_roots);
        }
        Ok(poem_tools::ToolExecution::new(
            poem_protocol::ToolResult::new(call.id.clone(), result.to_string(), false),
            Vec::new(),
        ))
    }
}

/// Publish a topic message to active subscribed members in one durable batch.
pub(crate) struct PostAgentChannelTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

struct ChannelPostIdentity<'a> {
    invocation_id: &'a str,
    sender: Option<&'a AgentId>,
    topic: &'a str,
    message: &'a str,
    reply_to: Option<&'a str>,
}

impl ChannelPostIdentity<'_> {
    /// V2 identifies the logical call independently of membership. Passing a
    /// recipient set reproduces V1 exactly for already-persisted tool calls.
    fn digest(&self, legacy_recipients: Option<&[AgentId]>) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        if legacy_recipients.is_some() {
            hash.update(b"poem.agent-channel-post.v1\0");
        } else {
            hash.update(b"poem.agent-channel-post.v2\0");
            hash.update([u8::from(self.sender.is_some())]);
            for value in [
                self.sender.map_or("main", AgentId::as_str),
                self.invocation_id,
            ] {
                hash.update((value.len() as u64).to_le_bytes());
                hash.update(value.as_bytes());
            }
            return format!("{:x}", hash.finalize());
        }
        hash.update(self.sender.map_or("main", AgentId::as_str).as_bytes());
        hash.update(b"\0");
        hash.update(self.invocation_id.as_bytes());
        hash.update(b"\0");
        hash.update(self.topic.as_bytes());
        hash.update(b"\0");
        hash.update(self.message.as_bytes());
        hash.update(b"\0reply_to\0");
        if let Some(reply_to) = self.reply_to {
            hash.update(reply_to.as_bytes());
        }
        if let Some(recipients) = legacy_recipients {
            for recipient in recipients {
                hash.update(b"\0");
                hash.update(recipient.as_str().as_bytes());
            }
        }
        format!("{:x}", hash.finalize())
    }
}

fn channel_recipient_message_id(post_id: &str, recipient: &AgentId) -> String {
    poem_agent::channel_recipient_message_id(post_id, recipient)
}

#[derive(Default)]
struct ChannelPostAcceptance {
    post_id: String,
    retained_outgoing_copy: bool,
    recipients: BTreeMap<AgentId, String>,
    silent: bool,
    retained_archive_copy: bool,
}

/// Reconstruct acceptance from the authoritative records, not today's members.
/// Receipt IDs are verified against their recipient; outgoing copies never
/// become delivery receipts. V1 recovery needs no journal/schema migration.
fn accepted_channel_post(
    snapshot: &poem_agent::AgentOrchestratorSnapshot,
    identity: &ChannelPostIdentity<'_>,
    content: &str,
    notify: bool,
) -> Result<Option<ChannelPostAcceptance>, poem_tools::ToolError> {
    let mut posts = BTreeMap::<String, ChannelPostAcceptance>::new();
    let current_id = identity.digest(None);
    let conflict = || poem_tools::ToolError::InvalidInput {
        reason: "channel post invocation ID was already used with different input".into(),
    };
    if let Some(post) = snapshot
        .channel_archive_posts
        .iter()
        .find(|post| post.post_id == current_id)
    {
        let silent = post.delivery.is_none();
        if notify == silent
            || post.content != content
            || post.topic != identity.topic
            || post.sender.as_ref() != identity.sender
        {
            return Err(conflict());
        }
        if let Some(delivery) = &post.delivery {
            if delivery.recipients.iter().any(|(id, message_id)| {
                *message_id != channel_recipient_message_id(&post.post_id, id)
            }) {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: "invalid archived channel delivery identity".into(),
                });
            }
        }
        return Ok(Some(ChannelPostAcceptance {
            post_id: post.post_id.clone(),
            silent,
            retained_archive_copy: true,
            retained_outgoing_copy: post
                .delivery
                .as_ref()
                .is_some_and(|delivery| delivery.retained_outgoing_copy),
            recipients: post
                .delivery
                .as_ref()
                .map(|delivery| delivery.recipients.clone())
                .unwrap_or_default(),
        }));
    }
    for archived in &snapshot.channel_archive_posts {
        if archived.content != content
            || archived.topic != identity.topic
            || archived.sender.as_ref() != identity.sender
        {
            continue;
        }
        let Some(delivery) = &archived.delivery else {
            continue;
        };
        if delivery.recipients.iter().any(|(id, message_id)| {
            *message_id != channel_recipient_message_id(&archived.post_id, id)
        }) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "invalid archived channel delivery identity".into(),
            });
        }
        posts.insert(
            archived.post_id.clone(),
            ChannelPostAcceptance {
                post_id: archived.post_id.clone(),
                retained_outgoing_copy: delivery.retained_outgoing_copy,
                recipients: delivery.recipients.clone(),
                retained_archive_copy: true,
                silent: false,
            },
        );
    }
    for run in &snapshot.runs {
        for record in &run.pending_message_history {
            let Some(digest) = record
                .message_id
                .strip_prefix("agent-channel:")
                .and_then(|rest| rest.split(':').next())
            else {
                continue;
            };
            if record.message_id != channel_recipient_message_id(digest, &run.spec.id) {
                continue;
            }
            if digest == current_id && record.content != content {
                return Err(conflict());
            }
            if record.content != content
                || agent_channel_record_topic(record) != Some(identity.topic)
            {
                continue;
            }
            let post = posts
                .entry(digest.to_string())
                .or_insert_with(|| ChannelPostAcceptance {
                    post_id: digest.to_string(),
                    ..Default::default()
                });
            post.recipients
                .insert(run.spec.id.clone(), record.message_id.clone());
        }
        for message in &run.outbox {
            let Some(record) = agent_channel_outbox_record(run, message) else {
                continue;
            };
            let Some(digest) = record.message_id.split(':').nth(1) else {
                continue;
            };
            if digest == current_id && record.content != content {
                return Err(conflict());
            }
            if record.content != content
                || agent_channel_record_topic(&record) != Some(identity.topic)
            {
                continue;
            }
            posts
                .entry(digest.to_string())
                .or_insert_with(|| ChannelPostAcceptance {
                    post_id: digest.to_string(),
                    ..Default::default()
                })
                .retained_outgoing_copy = true;
        }
    }
    if let Some(post) = posts.remove(&current_id) {
        if !notify {
            return Err(conflict());
        }
        return Ok(Some(post));
    }
    let legacy = posts.into_values().find(|post| {
        let recipients = post.recipients.keys().cloned().collect::<Vec<_>>();
        identity.digest(Some(&recipients)) == post.post_id
    });
    if legacy.is_some() && !notify {
        return Err(conflict());
    }
    Ok(legacy)
}

impl PostAgentChannelTool {
    fn accepted_result(
        &self,
        call: &poem_protocol::ToolUse,
        topic: &str,
        reply_to: Option<&str>,
        post: ChannelPostAcceptance,
    ) -> poem_tools::ToolExecution {
        let recipients = post.recipients.into_iter().map(|(agent, message_id)| {
            serde_json::json!({"agent_id":agent.as_str(),"message_id":message_id,"status":"queued"})
        }).collect::<Vec<_>>();
        let mut result = serde_json::json!({
            "scope":"native_durable_agent_channel","session_id":self.0.session_id.as_str(),
            "channel_id":topic,"post_id":post.post_id,"reply_to":reply_to,
            "retained_outgoing_copy":post.retained_outgoing_copy,"queued_count":recipients.len(),
            "recipients":recipients,"observation":"durable channel post; Agent publishers retain an outgoing copy without self-delivery; queued_count and receipts cover only actual recipients; use post_id for replies or reads; acknowledgements are observable only within the caller's Agent subtree"
        });
        if post.retained_archive_copy {
            result["retained_archive_copy"] = serde_json::json!(true);
        }
        if post.silent {
            result["delivery_mode"] = serde_json::json!("silent");
            result["retained_archive_copy"] = serde_json::json!(true);
            result["observation"] = serde_json::json!(
                "durable silent channel storage only; no automatic subscription, queued recipient, mailbox wake, lease or acknowledgement; use post_id to read or reply"
            );
        }
        poem_tools::ToolExecution::new(
            poem_protocol::ToolResult::new(call.id.clone(), result.to_string(), false),
            Vec::new(),
        )
    }
}

impl poem_tools::Tool for PostAgentChannelTool {
    fn name(&self) -> &str {
        "PostAgentChannel"
    }
    fn description(&self) -> &str {
        "Store a durable channel post and notify active subscribed Agents in one atomic commit. The canonical post and original receipt identities survive independently of Agent mailbox/outbox retention. An Agent publisher must be an active member; it retains an outgoing copy without self-notification, including with zero recipients. The main conversation requires active channel members; members may opt out of notifications while the post remains archived. Set reply_to to an existing post_id for a nested reply. Set notify=false to save silently without queuing, waking or subscribing, including with no active recipients. Retries return original acceptance; changed input or notify mode is rejected. SetAgentChannelSubscriptions independently selects new discussions and specific discussion replies, while unconfigured members retain all-post delivery. Use ReadAgentChannel for history and WaitAgentMessage for current receipts in your subtree. Queue acceptance does not prove delivery or understanding; missing receipt records are not unacknowledged verdicts. Maximum 32 recipients and 32 KiB of UTF-8 text."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"channel_id":{"type":"string","minLength":1,"maxLength":64},"message":{"type":"string","minLength":1,"maxLength":32768},"reply_to":{"type":"string","minLength":64,"maxLength":64},"notify":{"type":"boolean","default":true}},"required":["channel_id","message"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input.keys().any(|key| {
            !matches!(
                key.as_str(),
                "channel_id" | "message" | "reply_to" | "notify"
            )
        }) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "PostAgentChannel accepts channel_id, message and optional reply_to/notify"
                    .into(),
            });
        }
        let notify = input
            .get("notify")
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "notify must be a boolean".into(),
                    })
            })
            .transpose()?
            .unwrap_or(true);
        let topic = input
            .get("channel_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "channel_id is required".into(),
            })?
            .to_string();
        let message = input
            .get("message")
            .and_then(serde_json::Value::as_str)
            .filter(|message| {
                !message.trim().is_empty()
                    && message.len() <= poem_tools::additional_tools::SEND_MESSAGE_MAX_TEXT_BYTES
            })
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "message must contain 1..=32768 UTF-8 bytes".into(),
            })?;
        let reply_to = input
            .get("reply_to")
            .map(|value| {
                value
                    .as_str()
                    .filter(|id| id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .map(str::to_string)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "reply_to must be a 64-character post_id from this channel".into(),
                    })
            })
            .transpose()?;
        if !valid_channel_id(&topic) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "invalid channel_id".into(),
            });
        }
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        let sender = self.1.caller.as_ref();
        let snapshot =
            self.0
                .supervisor
                .snapshot()
                .map_err(|error| poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
        if let Some(sender) = sender {
            let member = snapshot
                .runs
                .iter()
                .find(|run| &run.spec.id == sender)
                .is_some_and(|run| !run.is_terminal() && run.spec.subscriptions.contains(&topic));
            if !member {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: "Agent must subscribe to a topic before posting".into(),
                });
            }
        }
        let identity = ChannelPostIdentity {
            invocation_id: call.id.as_str(),
            sender,
            topic: &topic,
            message,
            reply_to: reply_to.as_deref(),
        };
        let sender_label = sender.map_or("main", AgentId::as_str);
        let reply_suffix = reply_to
            .as_ref()
            .map(|id| format!(" reply_to={id}"))
            .unwrap_or_default();
        let content =
            format!("[Agent channel #{topic} from {sender_label}{reply_suffix}]\n{message}");
        if let Some(accepted) = accepted_channel_post(&snapshot, &identity, &content, notify)? {
            return Ok(self.accepted_result(call, &topic, reply_to.as_deref(), accepted));
        }
        if let Some(reply_to) = reply_to.as_deref() {
            // A post outlives its recipients' subscriptions. Match the same
            // validated historical records used by ReadAgentChannel so a new
            // invited member can reply after the original members leave.
            let exists = snapshot
                .channel_archive_posts
                .iter()
                .any(|post| post.topic == topic && post.post_id == reply_to)
                || snapshot.runs.iter().any(|run| {
                    run.pending_message_history.iter().any(|record| {
                        record
                            .message_id
                            .strip_prefix("agent-channel:")
                            .and_then(|rest| rest.split(':').next())
                            == Some(reply_to)
                            && agent_channel_record_topic(record) == Some(topic.as_str())
                    }) || run
                        .outbox
                        .iter()
                        .filter_map(|message| agent_channel_outbox_record(run, message))
                        .any(|record| {
                            record
                                .message_id
                                .strip_prefix("agent-channel:")
                                .and_then(|rest| rest.split(':').next())
                                == Some(reply_to)
                                && agent_channel_record_topic(&record) == Some(topic.as_str())
                        })
                });
            if !exists {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: "reply_to does not identify a post in this channel".into(),
                });
            }
        }
        let thread_root = reply_to
            .as_deref()
            .map(|reply| {
                snapshot
                    .channel_thread_root(&topic, reply)
                    .map_err(|error| poem_tools::ToolError::InvalidInput {
                        reason: error.to_string(),
                    })
            })
            .transpose()?;
        let has_active_members = snapshot
            .runs
            .iter()
            .any(|run| !run.is_terminal() && run.spec.subscriptions.contains(&topic));
        let mut targets = snapshot
            .runs
            .iter()
            .filter(|run| {
                !run.is_terminal()
                    && run.spec.subscriptions.contains(&topic)
                    && sender != Some(&run.spec.id)
                    && snapshot.channel_notification_enabled(
                        &topic,
                        &run.spec.id,
                        thread_root.as_deref(),
                    )
            })
            .map(|run| run.spec.id.clone())
            .collect::<Vec<_>>();
        targets.sort();
        if notify && !has_active_members && sender.is_none() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "channel has no active members".into(),
            });
        }
        if notify && targets.len() > 32 {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "Agent channels are limited to 32 active recipients".into(),
            });
        }
        let batch_digest = identity.digest(None);
        let recipients = targets
            .into_iter()
            .map(|to| {
                let message_id = channel_recipient_message_id(&batch_digest, &to);
                poem_agent::PendingAgentMessageInput {
                    message_id,
                    to,
                    content: content.clone(),
                }
            })
            .collect::<Vec<_>>();
        let event_id = format!("agent-channel-post-event:{batch_digest}");
        if !notify {
            self.0.control_plane.append_topic_post(
                event_id,
                topic.clone(),
                sender,
                &batch_digest,
                content.clone(),
            )
        } else {
            self.0.control_plane.publish_subscribed_topic_post(
                event_id,
                topic.clone(),
                sender,
                &batch_digest,
                content.clone(),
                recipients,
            )
        }
        .map_err(|error| poem_tools::ToolError::InvalidInput {
            reason: error.to_string(),
        })?;
        // Another process may have won the same logical call with a different
        // membership snapshot. Report only the deliveries that actually committed.
        let committed =
            self.0
                .supervisor
                .snapshot()
                .map_err(|error| poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                })?;
        let accepted =
            accepted_channel_post(&committed, &identity, &content, notify)?.ok_or_else(|| {
                poem_tools::ToolError::InvalidInput {
                    reason: "channel post committed without recoverable acceptance records".into(),
                }
            })?;
        Ok(self.accepted_result(call, &topic, reply_to.as_deref(), accepted))
    }
}

/// Read durable channel posts with caller/member scope and bounded pagination.
pub(crate) struct ReadAgentChannelTool(pub(crate) SessionAgentHandles, pub(crate) AgentToolScope);

impl poem_tools::Tool for ReadAgentChannelTool {
    fn name(&self) -> &str {
        "ReadAgentChannel"
    }
    fn description(&self) -> &str {
        "Read or search a durable Agent channel's posted messages in commit order. Current or former members proven by retained durable posts can read channel history; a parent that manages channel members can read posts delivered to those visible descendants. Optional query filters message text case-insensitively; optional thread_root returns that post and all nested replies. Set view=threads to list discussions with root/latest previews and nested reply counts; query matches any post in the discussion, previews default to 240 Unicode characters. Threads accept sort=created (default) or activity and direction=oldest_first (default) or newest_first; order uses verified journal commits rather than wall-clock timestamps. For stable pages, reuse the returned snapshot_post_id with the same query/sort/direction and next_after_post_id or next_cursor; activity/newest_first continuations require this snapshot. It freezes post content/order, not permissions or receipt observations. Restart without snapshot and cursor to refresh. These three options require view=threads. Continue a discussion with thread_root or read a preview's post_id in segments. Use cursor for legacy offset pagination or after_post_id with next_after_post_id for stable keyset pagination while new posts arrive; in threads view the anchor is a thread_root. Do not combine cursors. Optional max_chars_per_post returns bounded previews. To read one full report in parts, set post_id and optional offset_chars/limit_chars (Unicode characters, default 4000); continue at next_offset_chars. Single-post reads cannot combine with query, thread_root, cursor, after_post_id, limit or max_chars_per_post. Threads view cannot combine with post_id or thread_root. Set timeout_ms (0..30000, default 0) to wait for a non-empty result, optionally after the last observed post_id or thread_root. Waiting can be cancelled and rechecks channel access. Does not acknowledge or remove messages."
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type":"object","properties":{"channel_id":{"type":"string","minLength":1,"maxLength":64},"view":{"type":"string","enum":["posts","threads"],"default":"posts"},"sort":{"type":"string","enum":["created","activity"]},"direction":{"type":"string","enum":["oldest_first","newest_first"]},"snapshot_post_id":{"type":"string","minLength":64,"maxLength":64},"query":{"type":"string","maxLength":256},"thread_root":{"type":"string","minLength":64,"maxLength":64},"cursor":{"type":"integer","minimum":0,"default":0},"after_post_id":{"type":"string","minLength":64,"maxLength":64},"limit":{"type":"integer","minimum":1,"maximum":50,"default":20},"max_chars_per_post":{"type":"integer","minimum":1,"maximum":4000},"post_id":{"type":"string","minLength":64,"maxLength":64},"offset_chars":{"type":"integer","minimum":0,"default":0},"limit_chars":{"type":"integer","minimum":1,"maximum":16000,"default":4000},"timeout_ms":{"type":"integer","minimum":0,"maximum":30000,"default":0}},"required":["channel_id"],"additionalProperties":false})
    }
    fn is_read_only(&self, _: &poem_protocol::ToolUse) -> bool {
        true
    }
    fn requires_permission(&self, _: &poem_protocol::ToolUse) -> bool {
        false
    }
    fn execute(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        self.execute_with_control(call, &poem_tools::ToolExecutionControl::new())
    }
    fn execute_with_control(
        &self,
        call: &poem_protocol::ToolUse,
        control: &poem_tools::ToolExecutionControl,
    ) -> Result<poem_tools::ToolExecution, poem_tools::ToolError> {
        let mut input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        let timeout_ms = input
            .remove("timeout_ms")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|value| *value <= 30_000)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason:
                            "ReadAgentChannel timeout_ms must be an integer from 0 through 30000"
                                .into(),
                    })
            })
            .transpose()?
            .unwrap_or(0);
        let read_call = poem_protocol::ToolUse::new(
            call.id.clone(),
            self.name(),
            serde_json::Value::Object(input).to_string(),
        )
        .map_err(|error| poem_tools::ToolError::InvalidInput {
            reason: error.to_string(),
        })?;
        let timeout = std::time::Duration::from_millis(timeout_ms);
        let started = std::time::Instant::now();
        loop {
            if control.is_timed_out() {
                return Err(poem_tools::ToolError::TimedOut {
                    tool_name: self.name().into(),
                });
            }
            if control.is_cancelled() {
                return Err(poem_tools::ToolError::Cancelled);
            }
            // Each page read refreshes durable state and caller/member authorization.
            // No mailbox subscription is installed or replaced by this observer.
            let mut page = self.read_page(&read_call)?;
            let has_messages = page
                .get("threads")
                .unwrap_or(&page["messages"])
                .as_array()
                .is_some_and(|messages| !messages.is_empty());
            if has_messages || started.elapsed() >= timeout {
                if timeout_ms > 0 {
                    page["timed_out"] = serde_json::json!(!has_messages);
                    page["elapsed_ms"] = serde_json::json!(started.elapsed().as_millis() as u64);
                }
                return Ok(poem_tools::ToolExecution::new(
                    poem_protocol::ToolResult::new(call.id.clone(), page.to_string(), false),
                    Vec::new(),
                ));
            }
            // Observe writers in other processes too, without holding session I/O,
            // journal locks, or a worker's mailbox wake slot during the wait.
            std::thread::sleep(
                timeout
                    .saturating_sub(started.elapsed())
                    .min(std::time::Duration::from_millis(100)),
            );
        }
    }
}

impl ReadAgentChannelTool {
    fn read_page(
        &self,
        call: &poem_protocol::ToolUse,
    ) -> Result<serde_json::Value, poem_tools::ToolError> {
        let input: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(&call.input_json).map_err(|error| {
                poem_tools::ToolError::InvalidInput {
                    reason: error.to_string(),
                }
            })?;
        if input.keys().any(|key| {
            !matches!(
                key.as_str(),
                "channel_id"
                    | "view"
                    | "query"
                    | "thread_root"
                    | "cursor"
                    | "after_post_id"
                    | "limit"
                    | "max_chars_per_post"
                    | "post_id"
                    | "offset_chars"
                    | "limit_chars"
                    | "sort"
                    | "direction"
                    | "snapshot_post_id"
            )
        }) {
            return Err(poem_tools::ToolError::InvalidInput { reason: "ReadAgentChannel accepts channel_id, optional view, query, thread_root, cursor, after_post_id, limit, max_chars_per_post, post_id, offset_chars, limit_chars and thread directory sort, direction, snapshot_post_id".into() });
        }
        let view = input
            .get("view")
            .map(|value| {
                value
                    .as_str()
                    .filter(|view| matches!(*view, "posts" | "threads"))
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "view must be posts or threads".into(),
                    })
            })
            .transpose()?
            .unwrap_or("posts");
        if view == "threads" && (input.contains_key("post_id") || input.contains_key("thread_root"))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "view=threads cannot be combined with post_id or thread_root".into(),
            });
        }
        if view != "threads"
            && ["sort", "direction", "snapshot_post_id"]
                .iter()
                .any(|key| input.contains_key(*key))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "sort, direction and snapshot_post_id require view=threads".into(),
            });
        }
        let sort = input
            .get("sort")
            .map(|value| {
                value
                    .as_str()
                    .filter(|sort| matches!(*sort, "created" | "activity"))
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "sort must be created or activity".into(),
                    })
            })
            .transpose()?
            .unwrap_or("created");
        let direction = input
            .get("direction")
            .map(|value| {
                value
                    .as_str()
                    .filter(|direction| matches!(*direction, "oldest_first" | "newest_first"))
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "direction must be oldest_first or newest_first".into(),
                    })
            })
            .transpose()?
            .unwrap_or("oldest_first");
        let snapshot_post_id = input.get("snapshot_post_id").map(|value|value.as_str().filter(|id|id.len()==64 && id.bytes().all(|byte|byte.is_ascii_hexdigit())).map(str::to_string).ok_or_else(||poem_tools::ToolError::InvalidInput {reason:"snapshot_post_id must be a 64-character readable post_id from this channel".into()})).transpose()?;
        let channel_id = input
            .get("channel_id")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                reason: "channel_id is required".into(),
            })?;
        if !valid_channel_id(channel_id) {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "invalid channel_id".into(),
            });
        }
        let post_id = input
            .get("post_id")
            .map(|value| {
                value
                    .as_str()
                    .filter(|id| id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .map(str::to_string)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "post_id must be a 64-character post_id from this channel".into(),
                    })
            })
            .transpose()?;
        if post_id.is_some()
            && [
                "query",
                "thread_root",
                "cursor",
                "after_post_id",
                "limit",
                "max_chars_per_post",
            ]
            .iter()
            .any(|key| input.contains_key(*key))
        {
            return Err(poem_tools::ToolError::InvalidInput {reason:"post_id cannot be combined with query, thread_root, cursor, after_post_id, limit or max_chars_per_post".into()});
        }
        if post_id.is_none()
            && (input.contains_key("offset_chars") || input.contains_key("limit_chars"))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "offset_chars and limit_chars require post_id".into(),
            });
        }
        let read_chars = |key: &str,
                          minimum: usize,
                          maximum: usize|
         -> Result<Option<usize>, poem_tools::ToolError> {
            input
                .get(key)
                .map(|value| {
                    value
                        .as_u64()
                        .and_then(|value| usize::try_from(value).ok())
                        .filter(|value| *value >= minimum && *value <= maximum)
                        .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                            reason: format!(
                                "{key} must be an integer from {minimum} through {maximum}"
                            ),
                        })
                })
                .transpose()
        };
        let offset_chars = read_chars("offset_chars", 0, usize::MAX)?.unwrap_or(0);
        let limit_chars = read_chars("limit_chars", 1, 16_000)?.unwrap_or(4_000);
        let preview_chars = read_chars("max_chars_per_post", 1, 4_000)?;
        let cursor = input
            .get("cursor")
            .map(|value| {
                value
                    .as_u64()
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "cursor must be a non-negative integer".into(),
                    })
            })
            .transpose()?
            .unwrap_or(0);
        let after_post_id = input
            .get("after_post_id")
            .map(|value| {
                value
                    .as_str()
                    .filter(|id| id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .map(str::to_string)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "after_post_id must be a 64-character post_id from this channel"
                            .into(),
                    })
            })
            .transpose()?;
        if after_post_id.is_some() && cursor != 0 {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "after_post_id cannot be combined with a non-zero cursor".into(),
            });
        }
        if view == "threads"
            && (sort == "activity" || direction == "newest_first")
            && (after_post_id.is_some() || cursor != 0)
            && snapshot_post_id.is_none()
        {
            return Err(poem_tools::ToolError::InvalidInput {reason:"activity or newest_first continuation requires the previous page's snapshot_post_id; restart without a cursor to refresh".into()});
        }
        let limit = input
            .get("limit")
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|value| usize::try_from(value).ok())
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "limit must be an integer from 1 through 50".into(),
                    })
            })
            .transpose()?
            .unwrap_or(20);
        let query = input
            .get("query")
            .map(|value| {
                value
                    .as_str()
                    .filter(|query| query.len() <= 256)
                    .map(str::to_string)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "query must be a string of at most 256 UTF-8 bytes".into(),
                    })
            })
            .transpose()?
            .unwrap_or_default();
        let thread_root = input
            .get("thread_root")
            .map(|value| {
                value
                    .as_str()
                    .filter(|id| id.len() == 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .map(str::to_string)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "thread_root must be a 64-character post_id from this channel"
                            .into(),
                    })
            })
            .transpose()?;
        if limit == 0 || limit > 50 {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "limit must be an integer from 1 through 50".into(),
            });
        }
        if !self.0.is_current() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: t("cli.sessionAgentState.staleGeneration"),
            });
        }
        let (snapshot, message_sequences, archive_sequences) = self
            .0
            .supervisor
            .snapshot_with_channel_history()
            .map_err(|error| poem_tools::ToolError::InvalidInput {
                reason: error.to_string(),
            })?;
        let visible = self.1.visible_ids_in_snapshot(&snapshot);
        let historical_member_ids = snapshot
            .runs
            .iter()
            .filter(|run| {
                agent_channel_topics_with_history(
                    run,
                    &snapshot.channel_archive_posts,
                    &snapshot.channel_registry,
                )
                .contains(channel_id)
            })
            .map(|run| run.spec.id.clone())
            .chain(
                snapshot
                    .channel_archive_posts
                    .iter()
                    .filter(|post| post.topic == channel_id)
                    .flat_map(|post| post.member_ids.iter().cloned()),
            )
            .chain(
                snapshot
                    .channel_registry
                    .get(channel_id)
                    .into_iter()
                    .flat_map(|metadata| metadata.member_ids.iter().cloned()),
            )
            .collect::<std::collections::BTreeSet<_>>();
        let caller_is_member = self
            .1
            .caller
            .as_ref()
            .is_some_and(|caller| historical_member_ids.contains(caller));
        let readable_members = if self.1.caller.is_none() || caller_is_member {
            historical_member_ids.clone()
        } else {
            historical_member_ids
                .intersection(&visible)
                .cloned()
                .collect()
        };
        if readable_members.is_empty()
            && !(self.1.caller.is_none() && snapshot.channel_registry.contains_key(channel_id))
        {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "channel is not available in the caller's membership scope".into(),
            });
        }
        let prefix = format!("[Agent channel #{channel_id} from ");
        // One record is retained per recipient; collapse those copies by the shared
        // batch digest embedded in message_id while aggregating delivery receipts.
        let mut posts = std::collections::BTreeMap::<
            String,
            (u64, String, String, Option<String>, u32, u32, u32, u64),
        >::new();
        let archives_by_id = snapshot
            .channel_archive_posts
            .iter()
            .map(|post| (post.post_id.as_str(), post))
            .collect::<BTreeMap<_, _>>();
        let silent_post_ids = snapshot
            .channel_archive_posts
            .iter()
            .filter(|post| post.delivery.is_none())
            .map(|post| post.post_id.as_str())
            .collect::<std::collections::BTreeSet<_>>();
        let mut observed_recipients =
            BTreeMap::<String, std::collections::BTreeSet<AgentId>>::new();
        let mut unavailable_receipts = BTreeMap::<String, usize>::new();
        for run in snapshot
            .runs
            .iter()
            .filter(|run| readable_members.contains(&run.spec.id))
        {
            let outgoing = run
                .outbox
                .iter()
                .filter_map(|message| agent_channel_outbox_record(run, message))
                .collect::<Vec<_>>();
            for (record, is_outgoing) in run
                .pending_message_history
                .iter()
                .map(|record| (record, false))
                .chain(outgoing.iter().map(|record| (record, true)))
            {
                let Some((header, body)) = record.content.split_once('\n') else {
                    continue;
                };
                let Some(header) = header
                    .strip_prefix(&prefix)
                    .and_then(|header| header.strip_suffix(']'))
                else {
                    continue;
                };
                if agent_channel_record_topic(record) != Some(channel_id) {
                    continue;
                }
                let (sender, reply_to) = match header.split_once(" reply_to=") {
                    Some((sender, reply_to))
                        if reply_to.len() == 64
                            && reply_to.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
                    {
                        (sender, Some(reply_to.to_string()))
                    }
                    Some(_) => continue,
                    None => (header, None),
                };
                let mut id_parts = record.message_id.split(':');
                if id_parts.next() != Some("agent-channel") {
                    continue;
                }
                let Some(digest) = id_parts.next() else {
                    continue;
                };
                if digest.len() != 64 || !digest.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    continue;
                }
                if let Some(post) = archives_by_id.get(digest) {
                    let delivery = post.delivery.as_ref().ok_or_else(|| {
                        poem_tools::ToolError::InvalidInput {
                            reason: "silent archive has an unexpected mailbox copy".into(),
                        }
                    })?;
                    let expected = if is_outgoing {
                        Some(format!("agent-channel:{digest}:outbox"))
                    } else {
                        delivery.recipients.get(&run.spec.id).cloned()
                    };
                    if post.content != record.content
                        || expected.as_deref() != Some(record.message_id.as_str())
                        || (is_outgoing
                            && (!delivery.retained_outgoing_copy
                                || post.sender.as_ref() != Some(&run.spec.id)))
                    {
                        return Err(poem_tools::ToolError::InvalidInput {
                            reason: "channel mailbox copy conflicts with its archive".into(),
                        });
                    }
                }
                let sequence = message_sequences
                    .get(&run.spec.id)
                    .and_then(|messages| messages.get(&record.message_id))
                    .copied()
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "channel message has no verified journal order".into(),
                    })?;
                let entry = posts.entry(digest.to_string()).or_insert((
                    record.queued_at_ms,
                    sender.to_string(),
                    body.to_string(),
                    reply_to,
                    0,
                    0,
                    0,
                    sequence,
                ));
                entry.7 = entry.7.min(sequence);
                entry.0 = entry.0.min(record.queued_at_ms);
                if !is_outgoing {
                    observed_recipients
                        .entry(digest.to_string())
                        .or_default()
                        .insert(run.spec.id.clone());
                    entry.4 = entry.4.saturating_add(1);
                    entry.5 = entry.5.max(record.delivery_attempts);
                    if record.acked_at_ms.is_some() {
                        entry.6 = entry.6.saturating_add(1);
                    }
                }
            }
        }
        for post in snapshot.channel_archive_posts.iter().filter(|post| {
            post.topic == channel_id
                && (self.1.caller.is_none()
                    || caller_is_member
                    || !post.member_ids.is_disjoint(&readable_members))
        }) {
            let (header, body) = post.content.split_once('\n').ok_or_else(|| {
                poem_tools::ToolError::InvalidInput {
                    reason: "invalid archived channel envelope".into(),
                }
            })?;
            let header = header
                .strip_prefix(&prefix)
                .and_then(|header| header.strip_suffix(']'))
                .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                    reason: "invalid archived channel envelope".into(),
                })?;
            let (sender, reply_to) = match header.split_once(" reply_to=") {
                Some((sender, reply_to))
                    if reply_to.len() == 64
                        && reply_to.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
                {
                    (sender, Some(reply_to.to_string()))
                }
                Some(_) => {
                    return Err(poem_tools::ToolError::InvalidInput {
                        reason: "invalid archived reply target".into(),
                    });
                }
                None => (header, None),
            };
            if sender != post.sender.as_ref().map_or("main", AgentId::as_str) {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: "invalid archived channel author".into(),
                });
            }
            let sequence = *archive_sequences.get(&post.post_id).ok_or_else(|| {
                poem_tools::ToolError::InvalidInput {
                    reason: "archived channel post has no verified journal order".into(),
                }
            })?;
            let existing = posts.get(&post.post_id);
            let (recipient_count, attempts, acked) = if let Some(delivery) = &post.delivery {
                if delivery.recipients.iter().any(|(id, message_id)| {
                    *message_id != channel_recipient_message_id(&post.post_id, id)
                }) {
                    return Err(poem_tools::ToolError::InvalidInput {
                        reason: "invalid archived channel delivery identity".into(),
                    });
                }
                let expected = delivery
                    .recipients
                    .keys()
                    .filter(|id| readable_members.contains(*id))
                    .collect::<std::collections::BTreeSet<_>>();
                let observed = observed_recipients.get(&post.post_id);
                let missing = expected
                    .iter()
                    .filter(|id| !observed.is_some_and(|observed| observed.contains(**id)))
                    .count();
                if missing > 0 {
                    unavailable_receipts.insert(post.post_id.clone(), missing);
                }
                (
                    expected.len() as u32,
                    existing.map_or(0, |post| post.5),
                    existing.map_or(0, |post| post.6),
                )
            } else {
                if existing.is_some() {
                    return Err(poem_tools::ToolError::InvalidInput {
                        reason: "duplicate silent channel post in archive and mailbox".into(),
                    });
                }
                (0, 0, 0)
            };
            if let Some(existing) = existing {
                if existing.1 != sender || existing.2 != body || existing.3 != reply_to {
                    return Err(poem_tools::ToolError::InvalidInput {
                        reason: "channel post content conflicts with its archive".into(),
                    });
                }
            }
            posts.insert(
                post.post_id.clone(),
                (
                    post.created_at_ms,
                    sender.to_string(),
                    body.to_string(),
                    reply_to,
                    recipient_count,
                    attempts,
                    acked,
                    sequence,
                ),
            );
        }
        // Freeze only post content/order, not authorization or live receipts. A
        // boundary is resolved in this read's ACL-filtered map on every page.
        let directory_snapshot = if view == "threads" {
            let boundary = if let Some(id) = snapshot_post_id.as_ref() {
                let post = posts
                    .get(id)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason:
                            "snapshot_post_id does not identify a readable post in this channel"
                                .into(),
                    })?;
                Some((post.7, post.0, id.clone()))
            } else {
                posts
                    .iter()
                    .map(|(id, post)| (post.7, post.0, id.clone()))
                    .max()
            };
            if let Some(boundary) = boundary.as_ref() {
                posts.retain(|id, post| {
                    (post.7, post.0, id.as_str()) <= (boundary.0, boundary.1, boundary.2.as_str())
                });
            }
            boundary.map(|(_, _, id)| id)
        } else {
            None
        };
        let query_folded = query.to_lowercase();
        if let Some(root) = thread_root.as_deref() {
            if !posts.contains_key(root) {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: "thread_root does not identify a post in this channel".into(),
                });
            }
        }
        // Build the reply index once and walk down from the requested root. This
        // keeps thread reads linear in the channel history instead of walking every
        // post's full parent chain (quadratic for a long nested thread).
        let mut replies_by_parent = std::collections::BTreeMap::<String, Vec<String>>::new();
        for (id, (_, _, _, reply_to, _, _, _, _)) in &posts {
            if let Some(parent) = reply_to.as_ref() {
                replies_by_parent
                    .entry(parent.clone())
                    .or_default()
                    .push(id.clone());
            }
        }
        if view == "threads" {
            // Group only the caller's readable records. Missing parents remain
            // explicit partial roots: never look outside this ACL-filtered map.
            let roots = posts.iter().filter(|(_, post)| {
                post.3
                    .as_ref()
                    .map_or(true, |parent| !posts.contains_key(parent))
            });
            let preview_limit = preview_chars.unwrap_or(240);
            let preview = |id: &str| {
                let (time, sender, body, reply_to, recipients, attempts, acked, sequence) =
                    &posts[id];
                let n_chars = body.chars().count();
                let next = preview_limit.min(n_chars);
                let mut result = serde_json::json!({"post_id":id,"post_sequence":sequence,"reply_to":reply_to,"sender":sender,
                    "message":body.chars().take(preview_limit).collect::<String>(),"queued_at_ms":time,
                    "recipient_count":recipients,"delivery_attempts":attempts,"acknowledged_count":acked,
                    "n_chars":n_chars,"next_offset_chars":next,"has_more_chars":next<n_chars,"content_truncated":next<n_chars});
                if silent_post_ids.contains(id) {
                    result["delivery_mode"] = serde_json::json!("silent");
                }
                if let Some(missing) = unavailable_receipts.get(id) {
                    result["unavailable_receipt_count"] = serde_json::json!(missing);
                    result["receipt_observation_complete"] = serde_json::json!(false);
                }
                result
            };
            let mut summaries = Vec::new();
            let mut visited = std::collections::BTreeSet::new();
            for (root, root_post) in roots {
                let mut pending = vec![root.as_str()];
                let mut latest = root.as_str();
                let mut count = 0usize;
                let mut matches = 0usize;
                while let Some(id) = pending.pop() {
                    if !visited.insert(id) {
                        continue;
                    }
                    let post = &posts[id];
                    count += 1;
                    if query_folded.is_empty() || post.2.to_lowercase().contains(&query_folded) {
                        matches += 1;
                    }
                    let previous = &posts[latest];
                    if (post.7, post.0, id) > (previous.7, previous.0, latest) {
                        latest = id;
                    }
                    if let Some(children) = replies_by_parent.get(id) {
                        pending.extend(children.iter().map(String::as_str));
                    }
                }
                if matches > 0 {
                    let activity = &posts[latest];
                    let order = if sort == "activity" {
                        (activity.7, activity.0, latest)
                    } else {
                        (root_post.7, root_post.0, root.as_str())
                    };
                    summaries.push((order.0,order.1,order.2,root.as_str(),serde_json::json!({
                        "thread_root":root,"root_post":preview(root),"latest_post":preview(latest),
                        "post_count":count,"reply_count":count.saturating_sub(1),"matching_post_count":matches,
                        "incomplete_root":root_post.3.is_some()
                    })));
                }
            }
            if visited.len() != posts.len() {
                return Err(poem_tools::ToolError::InvalidInput {
                    reason: "channel reply history contains a cycle without a readable root".into(),
                });
            }
            // Commit order tolerates wall-clock rollback. Snapshot boundaries keep
            // activity changes from moving discussions across continuation pages.
            summaries.sort_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
            if direction == "newest_first" {
                summaries.reverse();
            }
            let total = summaries.len();
            let start = if let Some(anchor) = after_post_id.as_deref() {
                summaries
                    .iter()
                    .position(|item| item.3 == anchor)
                    .map(|position| position + 1)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason:
                            "after_post_id does not identify a thread root in this channel result"
                                .into(),
                    })?
            } else {
                usize::try_from(cursor)
                    .ok()
                    .filter(|cursor| *cursor <= total)
                    .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                        reason: "cursor is past the end of the channel threads".into(),
                    })?
            };
            let end = start.saturating_add(limit).min(total);
            let next = if end < total {
                summaries.get(end.saturating_sub(1)).map(|item| item.3)
            } else {
                None
            };
            return Ok(
                serde_json::json!({"scope":"native_durable_agent_channel_threads","session_id":self.0.session_id.as_str(),
                "channel_id":channel_id,"view":"threads","query":if query.is_empty(){None}else{Some(query.as_str())},
                "sort":sort,"direction":direction,"snapshot_post_id":directory_snapshot,
                "cursor":cursor,"after_post_id":after_post_id,"next_cursor":end,"next_after_post_id":next,
                "total_threads":total,"remaining":total-end,"threads":summaries[start..end].iter().map(|item|&item.4).collect::<Vec<_>>(),
                "observation":"threads ordered by root creation or latest readable activity using verified first journal commits; snapshot_post_id freezes readable post content and order for continuation, not permissions or receipt observations; reuse query/sort/direction and snapshot with the next cursor, restart without them to refresh; query matches any readable post; previews use Unicode scalar limits; incomplete_root marks a missing readable parent; reading never acknowledges or triggers delivery; default created/oldest_first waiting observes new roots, not replies to old roots"}),
            );
        }
        let thread_posts = thread_root.as_ref().map(|root| {
            let mut included = std::collections::BTreeSet::new();
            let mut pending = vec![root.clone()];
            while let Some(id) = pending.pop() {
                if !included.insert(id.clone()) {
                    continue;
                } // corrupted cycles/repeated edges
                if let Some(children) = replies_by_parent.get(&id) {
                    pending.extend(children.iter().cloned());
                }
            }
            included
        });
        let mut ordered = posts
            .into_iter()
            .map(
                |(
                    id,
                    (
                        queued_at_ms,
                        sender,
                        body,
                        reply_to,
                        recipient_count,
                        delivery_attempts,
                        acknowledged_count,
                        sequence,
                    ),
                )| {
                    (
                        queued_at_ms,
                        id,
                        sender,
                        body,
                        reply_to,
                        recipient_count,
                        delivery_attempts,
                        acknowledged_count,
                        sequence,
                    )
                },
            )
            .filter(|(_, id, _, body, _, _, _, _, _)| {
                post_id.as_ref().map_or(true, |post| post == id)
                    && thread_posts
                        .as_ref()
                        .map_or(true, |posts| posts.contains(id))
                    && (query_folded.is_empty() || body.to_lowercase().contains(&query_folded))
            })
            .collect::<Vec<_>>();
        if post_id.is_some() && ordered.is_empty() {
            return Err(poem_tools::ToolError::InvalidInput {
                reason: "post_id does not identify a readable post in this channel".into(),
            });
        }
        // First appearance in the validated journal is the durable append order.
        // Timestamp/hash ties remain deterministic for legacy imported batches.
        ordered.sort_by(|a, b| {
            a.8.cmp(&b.8)
                .then_with(|| a.0.cmp(&b.0))
                .then_with(|| a.1.cmp(&b.1))
        });
        let total = ordered.len();
        let start = if let Some(anchor) = after_post_id.as_deref() {
            ordered
                .iter()
                .position(|item| item.1 == anchor)
                .map(|position| position + 1)
                .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                    reason: "after_post_id does not identify a post in this channel result".into(),
                })?
        } else {
            usize::try_from(cursor)
                .ok()
                .filter(|cursor| *cursor <= total)
                .ok_or_else(|| poem_tools::ToolError::InvalidInput {
                    reason: "cursor is past the end of the channel history".into(),
                })?
        };
        let end = start.saturating_add(limit).min(total);
        let next_after_post_id = if end < total {
            ordered
                .get(end.saturating_sub(1))
                .map(|item| item.1.as_str())
        } else {
            None
        };
        let mut messages = Vec::new();
        for (
            queued_at_ms,
            id,
            sender,
            body,
            reply_to,
            recipient_count,
            attempts,
            acked,
            sequence,
        ) in &ordered[start..end]
        {
            let mut message = serde_json::json!({"post_id":id,"post_sequence":sequence,"reply_to":reply_to,"sender":sender,"message":body,"queued_at_ms":queued_at_ms,"recipient_count":recipient_count,"delivery_attempts":attempts,"acknowledged_count":acked});
            if silent_post_ids.contains(id.as_str()) {
                message["delivery_mode"] = serde_json::json!("silent");
            }
            if let Some(missing) = unavailable_receipts.get(id) {
                message["unavailable_receipt_count"] = serde_json::json!(missing);
                message["receipt_observation_complete"] = serde_json::json!(false);
            }
            if post_id.is_some() || preview_chars.is_some() {
                let n_chars = body.chars().count();
                let offset = if post_id.is_some() { offset_chars } else { 0 };
                if offset > n_chars {
                    return Err(poem_tools::ToolError::InvalidInput {
                        reason: "offset_chars is past the end of this post".into(),
                    });
                }
                let count = preview_chars.unwrap_or(limit_chars);
                let text = body.chars().skip(offset).take(count).collect::<String>();
                let next = offset.saturating_add(count).min(n_chars);
                message["message"] = serde_json::json!(text);
                message["n_chars"] = serde_json::json!(n_chars);
                message["offset_chars"] = serde_json::json!(offset);
                message["next_offset_chars"] = serde_json::json!(next);
                message["has_more_chars"] = serde_json::json!(next < n_chars);
                message["content_truncated"] = serde_json::json!(offset > 0 || next < n_chars);
            }
            messages.push(message);
        }
        Ok(
            serde_json::json!({"scope":"native_durable_agent_channel_history","session_id":self.0.session_id.as_str(),"channel_id":channel_id,"query":if query.is_empty(){None}else{Some(query.as_str())},"thread_root":thread_root,"cursor":cursor,"after_post_id":after_post_id,"next_cursor":end,"next_after_post_id":next_after_post_id,"total_posts":total,"remaining":total-end,"messages":messages,"observation":"durable channel archive merged with verified mailbox and outgoing copies; recipient_count is the original readable queue acceptance, while attempts/acknowledgements are observed from retained mailboxes; unavailable_receipt_count marks missing receipt records, never an unacknowledged verdict; silent/outgoing copies are not extra recipients; query matches case-insensitive substrings; thread_root includes nested replies; first journal commit orders posts; reading never acknowledges or triggers delivery"}),
        )
    }
}

impl SessionAgentHandles {
    /// 为指定 session 创建新的空状态。
    pub fn new(session_id: &SessionId, tasks_output_root: PathBuf) -> Result<Self, String> {
        let max_active_agents = match std::env::var("POEM_AGENT_MAX_ACTIVE_AGENTS") {
            Ok(value) => configured_max_active_agents(Some(&value))?,
            Err(std::env::VarError::NotPresent) => None,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err("POEM_AGENT_MAX_ACTIVE_AGENTS must be valid Unicode".into());
            }
        };
        Self::new_with_max_active_agents(session_id, tasks_output_root, max_active_agents)
    }

    fn new_with_max_active_agents(
        session_id: &SessionId,
        tasks_output_root: PathBuf,
        max_active_agents: Option<usize>,
    ) -> Result<Self, String> {
        std::fs::create_dir_all(&tasks_output_root).map_err(|error| {
            t_with_params(
                "sessionAgentState.createTaskDirFailed",
                &[
                    ("path", &tasks_output_root.display().to_string()),
                    ("error", &error.to_string()),
                ],
            )
        })?;
        let task_snapshot_path = tasks_output_root.join("tasks.json");
        let task_manager = if task_snapshot_path.is_file() {
            TaskManager::load_snapshot(&task_snapshot_path).map_err(|error| {
                t_with_params(
                    "sessionAgentState.restoreTaskManagerFailed",
                    &[
                        ("path", &task_snapshot_path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                )
            })?
        } else {
            TaskManager::default()
        };
        let supervisor_path = tasks_output_root.join("agent-supervisor.jsonl");
        let supervisor = Arc::new(DurableAgentSupervisor::open(&supervisor_path).map_err(
            |error| {
                t_with_params(
                    "sessionAgentState.restoreSupervisorFailed",
                    &[
                        ("path", &supervisor_path.display().to_string()),
                        ("error", &error.to_string()),
                    ],
                )
            },
        )?);
        let control_plane = Arc::new(
            DurableAgentControlPlane::with_defaults(supervisor.clone())
                .with_max_active_agents(max_active_agents),
        );
        Ok(Self {
            owner_session_id: crate::subagent_transcript::read_owner_for_task_snapshot(
                &tasks_output_root.join("tasks.json"),
            )?
            .unwrap_or_else(|| session_id.as_str().to_string()),
            generation: poem_session::root_registry::generation(
                &crate::subagent_transcript::read_owner_for_task_snapshot(
                    &tasks_output_root.join("tasks.json"),
                )?
                .unwrap_or_else(|| session_id.as_str().to_string()),
            )?,
            session_id: session_id.clone(),
            orchestrator: supervisor.orchestrator(),
            control_plane,
            supervisor,
            task_manager: Arc::new(Mutex::new(task_manager)),
            output_store: Arc::new(TaskOutputDiskStore::new(tasks_output_root.clone())),
            recovery_started: Arc::new(AtomicBool::new(false)),
            active_agent_cancellations: Arc::new(Mutex::new(BTreeMap::new())),
            tasks_output_root,
        })
    }

    pub(crate) fn active_agent_cancellations(
        &self,
    ) -> Arc<Mutex<BTreeMap<AgentId, CancellationToken>>> {
        self.active_agent_cancellations.clone()
    }

    pub fn has_live_agent(&self, agent_id: &AgentId) -> bool {
        self.active_agent_cancellations
            .lock()
            .is_ok_and(|active| active.contains_key(agent_id))
    }

    pub fn is_current(&self) -> bool {
        poem_session::root_registry::generation_is_current(&self.owner_session_id, &self.generation)
    }

    pub fn task_snapshot_path(&self) -> PathBuf {
        self.tasks_output_root.join("tasks.json")
    }

    /// Cancel the durable worker and its actual in-process query together.
    pub fn cancel_agent(&self, agent_id: &AgentId) -> Result<(), String> {
        let _io = session_io_guard();
        if !self.is_current() {
            return Err(t("cli.sessionAgentState.staleGeneration"));
        }
        self.cancel_agent_during_close(agent_id)
    }
    fn cancel_agent_during_close(&self, agent_id: &AgentId) -> Result<(), String> {
        // 级联：把 agent 及其全部仍可取消的后代在日志里一次性标记为已取消，
        // 并触发它们各自**进程内查询**的取消令牌。只改日志不触发令牌，后代的查询会继续跑、继续花钱。
        let cancelled = self
            .control_plane
            .cancel_subtree(
                format!(
                    "session-stop:{}:{}",
                    agent_id.as_str(),
                    uuid::Uuid::new_v4()
                ),
                agent_id,
            )
            .map_err(|error| error.to_string())?;
        let registry = self
            .active_agent_cancellations
            .lock()
            .map_err(|_| t("cli.sessionAgentState.cancellationLockPoisoned"))?;
        // 根一定要触发（即便它在日志里已是终态而不在 `cancelled` 里：令牌触发是幂等的），
        // 再触发本次被取消的每个后代。
        for target in std::iter::once(agent_id).chain(cancelled.iter()) {
            if let Some(token) = registry.get(target) {
                token.cancel();
            }
        }
        Ok(())
    }

    pub fn todo_storage_path(&self) -> PathBuf {
        self.tasks_output_root
            .parent()
            .unwrap_or(&self.tasks_output_root)
            .join("todos.json")
    }

    pub fn persist_tasks(&self) -> Result<(), String> {
        let _io = session_io_guard();
        if !self.is_current() {
            return Err(t("cli.sessionAgentState.staleGeneration"));
        }
        self.task_manager
            .lock()
            .map_err(|_| t("cli.sessionAgentState.taskManagerLockPoisoned"))?
            .save_snapshot(&self.task_snapshot_path())
            .map_err(|error| error.to_string())
    }

    pub fn agent_event_page(
        &self,
        cursor: u64,
        limit: usize,
    ) -> Result<AgentLifecycleEventPage, String> {
        self.supervisor
            .event_page(cursor, limit)
            .map_err(|error| error.to_string())
    }

    pub fn agent_mailboxes(&self) -> Result<Vec<AgentMailboxSnapshot>, String> {
        self.supervisor
            .mailbox_snapshots()
            .map_err(|error| error.to_string())
    }

    pub fn work_graph_snapshot(
        &self,
        session_id: &SessionId,
    ) -> Result<SessionWorkGraphSnapshot, String> {
        let mut manager = self
            .task_manager
            .lock()
            .map_err(|_| t("cli.sessionAgentState.taskManagerLockPoisoned"))?;
        manager
            .refresh_snapshot(&self.task_snapshot_path())
            .map_err(|error| error.to_string())?;
        let tasks = manager.list();
        drop(manager);
        let todos = FileTodoStorage::new(self.todo_storage_path()).read_todos()?;
        let agent_snapshot = self
            .supervisor
            .snapshot()
            .map_err(|error| error.to_string())?;
        let mut agents = agent_snapshot
            .runs
            .into_iter()
            .map(|run| WorkAgentProjection {
                id: run.spec.id.as_str().to_string(),
                role: run.spec.role,
                status: run.status.as_legacy_str().to_string(),
                current_task_id: None,
            })
            .collect::<Vec<_>>();
        for owner in tasks.iter().filter_map(|task| task.owner.as_deref()) {
            if !agents.iter().any(|agent| agent.id == owner) {
                agents.push(WorkAgentProjection {
                    id: owner.to_string(),
                    role: owner.to_string(),
                    status: "idle".to_string(),
                    current_task_id: None,
                });
            }
        }
        agents.sort_by(|left, right| left.id.cmp(&right.id));
        let todo_projections = todos
            .iter()
            .map(|todo| WorkTodoProjection {
                id: todo.id.clone(),
                content: todo.content.clone(),
                status: todo.status.clone(),
                owner_agent_id: None,
                task_id: None,
            })
            .collect::<Vec<_>>();
        let graph = WorkGraph::build(&tasks, &todo_projections, &agents)
            .map_err(|error| error.to_string())?;
        Ok(SessionWorkGraphSnapshot {
            session_id: session_id.as_str().to_string(),
            graph,
            tasks,
            todos,
            agents,
        })
    }
}

/// 进程内按 session id 复用 orchestrator，避免每轮 query 新建导致 SendMessage 无人消费。
#[derive(Clone, Default)]
pub struct SessionAgentStateRegistry {
    inner: Arc<Mutex<HashMap<String, SessionAgentHandles>>>,
    closing: Arc<Mutex<HashMap<String, String>>>,
}

impl fmt::Debug for SessionAgentStateRegistry {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let session_count = registry_lock(&self.inner).len();
        formatter
            .debug_struct("SessionAgentStateRegistry")
            .field("session_count", &session_count)
            .finish()
    }
}

impl SessionAgentStateRegistry {
    pub fn close_parent(&self, parent: &str) -> Result<(), String> {
        poem_session::root_registry::advance_generation(parent)?;
        self.closing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(parent.into(), parent.into());
        let handles = self
            .all_session_handles()
            .into_iter()
            .filter(|(id, handles)| {
                id == parent
                    || crate::subagent_transcript::owner_for_task_snapshot(
                        &handles.task_snapshot_path(),
                    )
                    .as_deref()
                        == Some(parent)
            })
            .collect::<Vec<_>>();
        {
            let mut closing = self.closing.lock().unwrap_or_else(|e| e.into_inner());
            closing.insert(parent.into(), parent.into());
            closing.extend(
                handles
                    .iter()
                    .map(|(id, _)| (id.clone(), parent.to_string())),
            );
        }
        for (_, handles) in handles {
            for run in handles
                .supervisor
                .snapshot()
                .map_err(|e| e.to_string())?
                .runs
            {
                if !run.is_terminal() {
                    handles.cancel_agent_during_close(&run.spec.id)?;
                }
            }
        }
        Ok(())
    }

    pub fn finish_parent_close(&self, parent: &str, committed: bool) {
        let mut closing = self.closing.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = registry_lock(&self.inner);
        if committed {
            map.retain(|id, _| closing.get(id).is_none_or(|owner| owner != parent));
        } else {
            closing.retain(|_, owner| owner != parent);
        }
    }

    pub fn reopen_parent(&self, parent: &str) -> Result<(), String> {
        if poem_session::root_registry::is_deleted(parent) {
            return Err(t("cli.sessionAgentState.cannotReopenDeleted"));
        }
        let mut closing = self.closing.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = registry_lock(&self.inner);
        map.retain(|_, handles| handles.owner_session_id != parent);
        closing.retain(|_, owner| owner != parent);
        Ok(())
    }

    /// 获取或创建会话级 agent 句柄。
    pub fn handles_for_session(
        &self,
        session_id: &SessionId,
        tasks_output_root: PathBuf,
    ) -> Result<SessionAgentHandles, String> {
        let key = session_id.as_str().to_string();
        let owner = crate::subagent_transcript::read_owner_for_task_snapshot(
            &tasks_output_root.join("tasks.json"),
        )?;
        let closing = self.closing.lock().unwrap_or_else(|e| e.into_inner());
        if closing.contains_key(&key)
            || owner
                .as_ref()
                .is_some_and(|owner| closing.contains_key(owner))
            || poem_session::root_registry::is_deleted(&key)
            || owner
                .as_deref()
                .is_some_and(poem_session::root_registry::is_deleted)
        {
            return Err(t("cli.sessionAgentState.closingOrDeleted"));
        }
        let mut map = registry_lock(&self.inner);
        if let Some(handles) = map.get(&key) {
            if !same_storage_root(&handles.tasks_output_root, &tasks_output_root) {
                return Err(t("cli.sessionAgentState.storageRootBound"));
            }
            if handles.is_current() {
                return Ok(handles.clone());
            }
            map.remove(&key);
        }
        let handles = SessionAgentHandles::new(session_id, tasks_output_root)?;
        map.insert(key, handles.clone());
        Ok(handles)
    }

    /// 返回当前进程中已经建立的所有会话句柄快照。
    ///
    /// 只克隆 Arc 句柄，不克隆 orchestrator/task 内容，供 GUI/TUI 状态投影使用。
    pub fn all_session_handles(&self) -> Vec<(String, SessionAgentHandles)> {
        let map = registry_lock(&self.inner);
        let mut handles = map
            .iter()
            .map(|(session_id, handles)| (session_id.clone(), handles.clone()))
            .collect::<Vec<_>>();
        handles.sort_by(|left, right| left.0.cmp(&right.0));
        handles
    }

    /// 读取已存在的会话句柄；不存在时不创建空状态。
    pub fn existing_handles_for_session(
        &self,
        session_id: &SessionId,
    ) -> Option<SessionAgentHandles> {
        registry_lock(&self.inner).get(session_id.as_str()).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::SessionAgentStateRegistry;
    use poem_agent::{AgentId, AgentSpec, AgentStatus};
    use poem_protocol::{SessionId, ToolUse, ToolUseId};
    use poem_task::{TaskId, TaskKind, WorkEdgeKind, WorkNodeKind};
    use poem_tools::{FileTodoStorage, TodoItem, TodoStorage, Tool};
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn wait_message_call(input: &str) -> ToolUse {
        ToolUse::new(
            ToolUseId::new("wait-message-test").unwrap(),
            "WaitAgentMessage",
            input,
        )
        .unwrap()
    }

    #[test]
    fn reported_tool_failures_long_channel_names_keep_bounded_stable_ids() {
        let root = std::env::temp_dir().join(format!("poem-channel-name-{}", uuid::Uuid::new_v4()));
        let session = SessionId::new(format!("channel-name-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.join("tasks")).unwrap();
        let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let tool = super::CreateAgentChannelTool(handles, scope);
        let call = |name: &str| {
            ToolUse::new(
                ToolUseId::new("same-create-call").unwrap(),
                "CreateAgentChannel",
                serde_json::json!({"name":name}).to_string(),
            )
            .unwrap()
        };
        let parse = |execution: poem_tools::ToolExecution| {
            serde_json::from_str::<serde_json::Value>(&execution.result.content).unwrap()
        };
        let reported = call("tool-test-channel");
        let created = parse(tool.execute(&reported).unwrap());
        assert_eq!(created["name"], "tool-test-channel");
        assert_eq!(created, parse(tool.execute(&reported).unwrap()));
        let prefix = "a".repeat(127);
        let first = parse(tool.execute(&call(&format!("{prefix}a"))).unwrap());
        let second = parse(tool.execute(&call(&format!("{prefix}b"))).unwrap());
        assert!(first["channel_id"].as_str().unwrap().len() <= 64);
        assert_ne!(first["channel_id"], second["channel_id"]);
        for invalid in ["A".into(), "a".repeat(129), "../bad".into(), "中文".into()] {
            assert!(tool.execute(&call(&invalid)).is_err());
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn session_agent_handles_apply_an_optional_session_wide_active_limit() {
        assert_eq!(super::configured_max_active_agents(None).unwrap(), None);
        assert_eq!(
            super::configured_max_active_agents(Some("0")).unwrap(),
            None
        );
        assert_eq!(
            super::configured_max_active_agents(Some("3")).unwrap(),
            Some(3)
        );
        assert!(super::configured_max_active_agents(Some("three")).is_err());

        let root =
            std::env::temp_dir().join(format!("poem-agent-active-cap-{}", uuid::Uuid::new_v4()));
        let session = SessionId::new(format!("agent-active-cap-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new_with_max_active_agents(
            &session,
            root.join("tasks"),
            Some(1),
        )
        .unwrap();
        assert_eq!(handles.control_plane.max_active_agents(), Some(1));
        let spec = |name: &str| AgentSpec {
            id: AgentId::new(name).unwrap(),
            role: "worker".into(),
            prompt: "work".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        let first = AgentId::new("cap-first").unwrap();
        handles
            .control_plane
            .launch("cap-launch-first", None, spec(first.as_str()))
            .unwrap();
        assert!(
            handles
                .control_plane
                .launch("cap-launch-blocked", Some(&first), spec("cap-blocked"))
                .is_err()
        );
        handles
            .control_plane
            .complete("cap-complete-first", &first, None)
            .unwrap();
        handles
            .control_plane
            .launch("cap-launch-after-release", None, spec("cap-after-release"))
            .unwrap();

        drop(handles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn send_message_to_agents_fans_out_atomically_only_within_callers_active_subtree() {
        let root =
            std::env::temp_dir().join(format!("poem-send-agent-fanout-{}", uuid::Uuid::new_v4()));
        let session = SessionId::new(format!("fanout-session-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.join("tasks")).unwrap();
        let root_id = AgentId::new("fanout-root").unwrap();
        let caller_id = AgentId::new("fanout-caller").unwrap();
        let child_id = AgentId::new("fanout-child").unwrap();
        let sibling_id = AgentId::new("fanout-sibling").unwrap();
        let make_spec = |id: &AgentId| AgentSpec {
            id: id.clone(),
            role: "test".into(),
            prompt: "private".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        handles
            .control_plane
            .launch("fanout-launch-root", None, make_spec(&root_id))
            .unwrap();
        handles
            .control_plane
            .launch(
                "fanout-launch-caller",
                Some(&root_id),
                make_spec(&caller_id),
            )
            .unwrap();
        handles
            .control_plane
            .launch(
                "fanout-launch-child",
                Some(&caller_id),
                make_spec(&child_id),
            )
            .unwrap();
        handles
            .control_plane
            .launch(
                "fanout-launch-sibling",
                Some(&root_id),
                make_spec(&sibling_id),
            )
            .unwrap();
        let mut caller_context = crate::CliContext::snapshot();
        caller_context.agent_worker_name = Some(caller_id.as_str().to_string());
        let tool = super::SendMessageToAgentsTool(
            handles.clone(),
            super::AgentToolScope::for_context(&caller_context).unwrap(),
        );
        assert!(
            !tool.is_read_only(
                &ToolUse::new(
                    ToolUseId::new("fanout-send").unwrap(),
                    "SendMessageToAgents",
                    r#"{"message":"hello"}"#
                )
                .unwrap()
            )
        );
        assert!(
            tool.requires_permission(
                &ToolUse::new(
                    ToolUseId::new("fanout-send-permission").unwrap(),
                    "SendMessageToAgents",
                    r#"{"message":"hello"}"#
                )
                .unwrap()
            )
        );
        let call = ToolUse::new(
            ToolUseId::new("fanout-send").unwrap(),
            "SendMessageToAgents",
            r#"{"message":"hello"}"#,
        )
        .unwrap();
        let first = tool.execute(&call).unwrap();
        let output: serde_json::Value = serde_json::from_str(&first.result.content).unwrap();
        assert_eq!(output["queued_count"], 1);
        assert_eq!(output["recipients"][0]["agent_id"], child_id.as_str());
        assert!(
            output["recipients"][0]["message_id"]
                .as_str()
                .unwrap()
                .len()
                <= 256
        );
        // Same tool-call ID replays the exact durable event and does not enqueue a duplicate.
        assert_eq!(
            tool.execute(&call).unwrap().result.content,
            first.result.content
        );
        assert!(
            handles
                .control_plane
                .pending_message_status(
                    &child_id,
                    output["recipients"][0]["message_id"].as_str().unwrap()
                )
                .unwrap()
                .is_some()
        );
        assert!(
            handles
                .control_plane
                .pending_message_status(
                    &sibling_id,
                    output["recipients"][0]["message_id"].as_str().unwrap()
                )
                .unwrap()
                .is_none()
        );
        for input in [
            r#"{}"#,
            r#"{"message":"   "}"#,
            r#"{"message":"hello","to":"*"}"#,
        ] {
            let invalid =
                ToolUse::new(ToolUseId::generated(), "SendMessageToAgents", input).unwrap();
            assert!(tool.execute(&invalid).is_err(), "{input}");
        }
        drop(handles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fanout_replay_keeps_first_recipients_and_rejects_changed_input_after_restart() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("fanout-retry-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let spec = |name: &str| AgentSpec {
            id: AgentId::new(name).unwrap(),
            role: "worker".into(),
            prompt: "private".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        let parent = AgentId::new("retry-parent").unwrap();
        let child = AgentId::new("retry-child").unwrap();
        handles
            .control_plane
            .launch("retry-parent-launch", None, spec(parent.as_str()))
            .unwrap();
        handles
            .control_plane
            .launch("retry-child-launch", Some(&parent), spec(child.as_str()))
            .unwrap();
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some(parent.as_str().into());
        let scope = super::AgentToolScope::for_context(&context).unwrap();
        let tool = super::SendMessageToAgentsTool(handles.clone(), scope.clone());
        let call = ToolUse::new(
            ToolUseId::new("retry-fanout").unwrap(),
            "SendMessageToAgents",
            r#"{"message":"状态更新🦀"}"#,
        )
        .unwrap();
        let first = tool.execute(&call).unwrap().result.content;
        let receipt: serde_json::Value = serde_json::from_str(&first).unwrap();
        assert_eq!(receipt["queued_count"], 1);
        let message_id = receipt["recipients"][0]["message_id"].as_str().unwrap();
        handles
            .control_plane
            .cancel("retry-child-finish", &child)
            .unwrap();
        let mut wake = handles.control_plane.subscribe_mailbox(&child);
        let bytes = std::fs::read(handles.supervisor.journal_path()).unwrap();
        assert_eq!(
            tool.execute(&call).unwrap().result.content,
            first,
            "zero active descendants must not turn an accepted retry into an error"
        );
        assert_eq!(
            std::fs::read(handles.supervisor.journal_path()).unwrap(),
            bytes
        );
        let later = AgentId::new("retry-later-child").unwrap();
        handles
            .control_plane
            .launch("retry-later-launch", Some(&parent), spec(later.as_str()))
            .unwrap();
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let restored_tool = super::SendMessageToAgentsTool(restored.clone(), scope.clone());
        let bytes = std::fs::read(handles.supervisor.journal_path()).unwrap();
        assert_eq!(restored_tool.execute(&call).unwrap().result.content, first);
        let changed = ToolUse::new(
            call.id.clone(),
            "SendMessageToAgents",
            r#"{"message":"changed"}"#,
        )
        .unwrap();
        assert!(
            restored_tool
                .execute(&changed)
                .unwrap_err()
                .to_string()
                .contains("different input")
        );
        assert_eq!(
            std::fs::read(handles.supervisor.journal_path()).unwrap(),
            bytes
        );
        assert!(
            restored
                .control_plane
                .pending_message_status(&later, message_id)
                .unwrap()
                .is_none()
        );
        assert!(!wake.wait_timeout(std::time::Duration::from_millis(5)));
        handles
            .control_plane
            .cancel("retry-parent-finish", &parent)
            .unwrap();
        assert!(
            restored_tool.execute(&call).is_err(),
            "a retired sender cannot perform even a successful replay"
        );
        poem_session::root_registry::advance_generation(&handles.owner_session_id).unwrap();
        assert!(restored_tool.execute(&call).is_err());
    }

    fn seed_legacy_fanout(
        handles: &super::SessionAgentHandles,
        sender: Option<&AgentId>,
        call: &ToolUse,
        content: &str,
        mut recipients: Vec<AgentId>,
    ) -> Vec<poem_agent::PendingAgentMessageInput> {
        use sha2::{Digest, Sha256};
        recipients.sort();
        let mut hash = Sha256::new();
        hash.update(b"poem.send-message-fanout.v1\0");
        hash.update(sender.map_or("main", AgentId::as_str).as_bytes());
        hash.update(b"\0");
        hash.update(call.id.as_str().as_bytes());
        hash.update(b"\0");
        hash.update(content.as_bytes());
        hash.update(b"\0recipients\0");
        for recipient in &recipients {
            hash.update(recipient.as_str().as_bytes());
            hash.update(b"\0");
        }
        let digest = format!("{:x}", hash.finalize());
        let messages = recipients
            .into_iter()
            .map(|to| {
                let mut hash = Sha256::new();
                hash.update(b"poem.send-message-fanout-recipient.v1\0");
                hash.update(digest.as_bytes());
                hash.update(b"\0");
                hash.update(to.as_str().as_bytes());
                poem_agent::PendingAgentMessageInput {
                    message_id: format!(
                        "send-message-fanout:{}:{:x}",
                        to.as_str(),
                        hash.finalize()
                    ),
                    to,
                    content: content.into(),
                }
            })
            .collect::<Vec<_>>();
        handles
            .control_plane
            .queue_pending_batch(
                format!("send-message-fanout-event:{digest}"),
                messages.clone(),
            )
            .unwrap();
        messages
    }

    #[test]
    fn fanout_legacy_receipts_recover_after_membership_changes_without_rewriting_history() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("fanout-legacy-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let spec = |name: &str| AgentSpec {
            id: AgentId::new(name).unwrap(),
            role: "worker".into(),
            prompt: "private".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        let caller = AgentId::new("legacy-parent").unwrap();
        let original = AgentId::new("legacy-original").unwrap();
        handles
            .control_plane
            .launch("legacy-parent-launch", None, spec(caller.as_str()))
            .unwrap();
        handles
            .control_plane
            .launch(
                "legacy-original-launch",
                Some(&caller),
                spec(original.as_str()),
            )
            .unwrap();
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some(caller.as_str().into());
        let scope = super::AgentToolScope::for_context(&context).unwrap();
        let call = ToolUse::new(
            ToolUseId::new("legacy-fanout-call").unwrap(),
            "SendMessageToAgents",
            r#"{"message":"legacy report"}"#,
        )
        .unwrap();
        let messages = seed_legacy_fanout(
            &handles,
            Some(&caller),
            &call,
            "legacy report",
            vec![original.clone()],
        );
        let expected = super::SendMessageToAgentsTool(handles.clone(), scope.clone())
            .acceptance(&call, messages)
            .result
            .content;
        handles
            .control_plane
            .cancel("legacy-original-done", &original)
            .unwrap();
        handles
            .control_plane
            .launch("legacy-later-launch", Some(&caller), spec("legacy-later"))
            .unwrap();
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let tool = super::SendMessageToAgentsTool(restored.clone(), scope.clone());
        let bytes = std::fs::read(restored.supervisor.journal_path()).unwrap();
        assert_eq!(tool.execute(&call).unwrap().result.content, expected);
        assert_eq!(
            std::fs::read(restored.supervisor.journal_path()).unwrap(),
            bytes
        );
        let snapshot = restored.supervisor.snapshot().unwrap();
        assert!(
            snapshot
                .runs
                .iter()
                .find(|run| run.spec.id.as_str() == "legacy-later")
                .unwrap()
                .pending_message_history
                .is_empty()
        );
        let visible = [original.clone()].into_iter().collect();
        assert!(
            super::legacy_fanout_acceptance(&restored, &scope, &call, "legacy report", &visible)
                .unwrap()
                .is_some()
        );
        assert!(
            super::legacy_fanout_acceptance(
                &restored,
                &scope,
                &call,
                "legacy report",
                &Default::default()
            )
            .is_err()
        );
        // Old runtimes could commit two sets for one logical invocation. Reject
        // ambiguity; choosing either would hide an already duplicated broadcast.
        seed_legacy_fanout(
            &restored,
            Some(&caller),
            &call,
            "legacy report",
            vec![AgentId::new("legacy-later").unwrap()],
        );
        let bytes = std::fs::read(restored.supervisor.journal_path()).unwrap();
        assert!(
            tool.execute(&call)
                .unwrap_err()
                .to_string()
                .contains("multiple acceptances")
        );
        assert_eq!(
            std::fs::read(restored.supervisor.journal_path()).unwrap(),
            bytes
        );
    }

    #[test]
    fn fanout_call_identity_separates_main_conversation_and_agent_named_main() {
        let root = tempfile::tempdir().unwrap();
        let session =
            SessionId::new(format!("fanout-main-identity-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let caller = AgentId::new("main").unwrap();
        let child = AgentId::new("main-child").unwrap();
        for (id, parent) in [(&caller, None), (&child, Some(&caller))] {
            handles
                .control_plane
                .launch(
                    format!("launch-{}", id.as_str()),
                    parent,
                    AgentSpec {
                        id: id.clone(),
                        role: "worker".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let mut context = crate::CliContext::snapshot();
        let main = super::SendMessageToAgentsTool(
            handles.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        context.agent_worker_name = Some("main".into());
        let child_tool = super::SendMessageToAgentsTool(
            handles.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        let call = ToolUse::new(
            ToolUseId::new("shared-fanout-call").unwrap(),
            "SendMessageToAgents",
            r#"{"message":"same body"}"#,
        )
        .unwrap();
        let first: serde_json::Value =
            serde_json::from_str(&main.execute(&call).unwrap().result.content).unwrap();
        let second: serde_json::Value =
            serde_json::from_str(&child_tool.execute(&call).unwrap().result.content).unwrap();
        assert_eq!(first["queued_count"], 2);
        assert_eq!(second["queued_count"], 1);
        assert_eq!(second["recipients"][0]["agent_id"], child.as_str());
        let main_child_receipt = first["recipients"]
            .as_array()
            .unwrap()
            .iter()
            .find(|receipt| receipt["agent_id"] == child.as_str())
            .unwrap();
        assert_ne!(
            main_child_receipt["message_id"],
            second["recipients"][0]["message_id"]
        );
        assert_eq!(
            handles
                .supervisor
                .snapshot()
                .unwrap()
                .runs
                .iter()
                .find(|run| run.spec.id == child)
                .unwrap()
                .pending_message_history
                .len(),
            2
        );
    }

    #[test]
    fn competing_channel_calls_with_one_id_cannot_commit_different_reports() {
        let root = tempfile::tempdir().unwrap();
        let session =
            SessionId::new(format!("competing-channel-post-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let recipient = AgentId::new("concurrent-report-recipient").unwrap();
        handles
            .control_plane
            .launch(
                "launch-recipient",
                None,
                AgentSpec {
                    id: recipient.clone(),
                    role: "reviewer".into(),
                    prompt: "private".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        handles
            .control_plane
            .subscribe_topic(
                "join-concurrent-report-channel",
                &recipient,
                "channel-concurrent-reports",
            )
            .unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut workers = Vec::new();
        for body in ["first competing report", "second competing report"] {
            let writer =
                super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
            let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
            let start = barrier.clone();
            workers.push(std::thread::spawn(move || {
                let call = ToolUse::new(
                    ToolUseId::new("shared-concurrent-call").unwrap(),
                    "PostAgentChannel",
                    serde_json::json!({"channel_id":"channel-concurrent-reports","message":body})
                        .to_string(),
                )
                .unwrap();
                start.wait();
                super::PostAgentChannelTool(writer, scope).execute(&call)
            }));
        }
        let outcomes = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            outcomes.iter().filter(|outcome| outcome.is_ok()).count(),
            1,
            "one logical ID has exactly one accepted payload"
        );
        let rejected = outcomes
            .iter()
            .find_map(|outcome| outcome.as_ref().err())
            .unwrap();
        assert!(
            rejected.to_string().contains("different input"),
            "{rejected}"
        );
        let accepted = outcomes.into_iter().find_map(Result::ok).unwrap();
        let accepted: serde_json::Value = serde_json::from_str(&accepted.result.content).unwrap();
        let snapshot = handles.supervisor.snapshot().unwrap();
        let run = snapshot
            .runs
            .iter()
            .find(|run| run.spec.id == recipient)
            .unwrap();
        assert_eq!(
            run.pending_message_history.len(),
            1,
            "a losing conflicting call cannot leave a second delivery"
        );
        assert_eq!(
            run.pending_message_history[0].message_id,
            accepted["recipients"][0]["message_id"].as_str().unwrap()
        );
        assert_eq!(run.pending_message_history[0].delivery_attempts, 0);
        assert!(run.pending_message_history[0].acked_at_ms.is_none());
    }

    #[test]
    fn channel_post_identity_separates_callers_and_embedded_field_delimiters() {
        let caller = AgentId::new("main").unwrap();
        let identity = super::ChannelPostIdentity {
            invocation_id: "call",
            sender: None,
            topic: "channel-report",
            message: "report",
            reply_to: None,
        };
        let child_identity = super::ChannelPostIdentity {
            sender: Some(&caller),
            ..identity
        };
        assert_ne!(
            identity.digest(None),
            child_identity.digest(None),
            "Agent named main is distinct from the main conversation"
        );
        let left_caller = AgentId::new("a\0b").unwrap();
        let right_caller = AgentId::new("a").unwrap();
        let left = super::ChannelPostIdentity {
            sender: Some(&left_caller),
            invocation_id: "c",
            ..identity
        };
        let right = super::ChannelPostIdentity {
            sender: Some(&right_caller),
            invocation_id: "b\0c",
            ..identity
        };
        assert_ne!(
            left.digest(None),
            right.digest(None),
            "length framing must distinguish embedded NUL delimiters"
        );
        assert_ne!(
            identity.digest(None),
            super::ChannelPostIdentity {
                invocation_id: "different-call",
                ..identity
            }
            .digest(None)
        );
        assert_eq!(
            identity.digest(None),
            super::ChannelPostIdentity {
                message: "changed",
                ..identity
            }
            .digest(None),
            "payload conflict uses the same logical identity"
        );
        assert_eq!(
            identity.digest(None),
            super::ChannelPostIdentity {
                topic: "channel-other",
                ..identity
            }
            .digest(None)
        );
        assert_eq!(
            identity.digest(None),
            super::ChannelPostIdentity {
                reply_to: Some("root"),
                ..identity
            }
            .digest(None)
        );
    }

    #[test]
    fn indexed_channel_reads_and_scope_use_one_verified_snapshot_after_independent_tree_changes() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("indexed-scope-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let first = AgentId::new("index-owner-a").unwrap();
        let second = AgentId::new("index-owner-b").unwrap();
        let child = AgentId::new("index-scoped-child").unwrap();
        for (id, parent) in [(&first, None), (&second, None), (&child, Some(&first))] {
            handles
                .control_plane
                .launch(
                    format!("seed-{}", id.as_str()),
                    parent,
                    AgentSpec {
                        id: id.clone(),
                        role: "worker".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let main_scope =
            super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let channel = super::CreateAgentChannelTool(handles.clone(), main_scope.clone())
            .execute(&call(
                "CreateAgentChannel",
                serde_json::json!({"name":"indexed-scope","agent_ids":[child.as_str()]}),
            ))
            .unwrap();
        let channel: serde_json::Value = serde_json::from_str(&channel.result.content).unwrap();
        let topic = channel["channel_id"].as_str().unwrap();
        super::PostAgentChannelTool(handles.clone(), main_scope)
            .execute(&call(
                "PostAgentChannel",
                serde_json::json!({"channel_id":topic,"message":"bounded report"}),
            ))
            .unwrap();
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some(first.as_str().into());
        let first_scope = super::AgentToolScope::for_context(&context).unwrap();
        let read = call("ReadAgentChannel", serde_json::json!({"channel_id":topic}));
        let first_reader = super::ReadAgentChannelTool(handles.clone(), first_scope.clone());
        first_reader.execute(&read).unwrap();
        let old = handles.supervisor.snapshot().unwrap();
        assert!(first_scope.visible_ids_in_snapshot(&old).contains(&child));
        let independent =
            poem_agent::DurableAgentSupervisor::open(handles.supervisor.journal_path()).unwrap();
        // Host-side fixture mutation only: no public reparent tool is introduced.
        independent
            .commit("independent-tree-replacement", "test-tree-change", |orch| {
                orch.get_run_mut(&child).unwrap().control_parent = Some(second.clone());
                Ok(())
            })
            .unwrap();
        // Pure scope derivation must stay on the supplied snapshot, even after
        // the underlying journal changes. Production content uses that same input.
        assert!(first_scope.visible_ids_in_snapshot(&old).contains(&child));
        assert!(first_reader.execute(&read).is_err());
        let current = handles.supervisor.snapshot().unwrap();
        assert!(first_scope.visible_ids_in_snapshot(&current).is_empty());
        let agents = super::ListAgentsTool(handles.clone(), first_scope.clone())
            .execute(&call("ListAgents", serde_json::json!({})))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&agents.result.content).unwrap()["count"],
            0
        );
        let channels = super::ListAgentChannelsTool(handles.clone(), first_scope)
            .execute(&call("ListAgentChannels", serde_json::json!({})))
            .unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&channels.result.content).unwrap()["channels"].as_array().unwrap().is_empty());
        context.agent_worker_name = Some(second.as_str().into());
        let second_scope = super::AgentToolScope::for_context(&context).unwrap();
        let before = std::fs::read(handles.supervisor.journal_path()).unwrap();
        let observed = super::ReadAgentChannelTool(handles.clone(), second_scope)
            .execute(&read)
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&observed.result.content).unwrap()["messages"]
                [0]["message"],
            "bounded report"
        );
        assert_eq!(
            std::fs::read(handles.supervisor.journal_path()).unwrap(),
            before
        );
    }

    #[test]
    fn channel_post_replay_recovers_v1_posts_without_rewriting_the_journal() {
        let cases = [
            (
                None,
                false,
                false,
                "0b190969d5627614e2631abb7987d5412a70834ec8579bead8c624cc2e26d967",
            ),
            (
                Some("legacy-owner"),
                false,
                false,
                "04313c83dedf7a28b5d45f8ccea43a7b9611ec9b1f7b15f9ad7e836d98979728",
            ),
            (
                Some("legacy-owner"),
                true,
                false,
                "04313c83dedf7a28b5d45f8ccea43a7b9611ec9b1f7b15f9ad7e836d98979728",
            ),
            (
                Some("legacy-owner"),
                true,
                true,
                "e3cf32c81c45401a9d742f03c9f6f7d3bb91cd5b587545ddb72991ceff411f43",
            ),
        ];
        for (sender, retain, empty, legacy_digest) in cases {
            let root = tempfile::tempdir().unwrap();
            let session = SessionId::new(format!("legacy-retry-{}", uuid::Uuid::new_v4())).unwrap();
            let handles =
                super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
            let topic = "channel-legacy-retry";
            for name in ["legacy-owner", "legacy-original", "legacy-later"] {
                let id = AgentId::new(name).unwrap();
                handles
                    .control_plane
                    .launch(
                        format!("launch-{name}"),
                        None,
                        AgentSpec {
                            id: id.clone(),
                            role: "reviewer".into(),
                            prompt: "private".into(),
                            background: true,
                            capabilities: Vec::new(),
                            subscriptions: Vec::new(),
                            max_runtime_secs: None,
                            max_message_rounds: None,
                        },
                    )
                    .unwrap();
                if name == "legacy-owner" || (name == "legacy-original" && !empty) {
                    handles
                        .control_plane
                        .subscribe_topic(format!("join-{name}"), &id, topic)
                        .unwrap();
                }
            }
            let sender_id = sender.map(|id| AgentId::new(id).unwrap());
            let content = format!(
                "[Agent channel #{topic} from {}]\nlegacy report",
                sender.unwrap_or("main")
            );
            let targets = if empty {
                vec![]
            } else if sender.is_some() {
                vec!["legacy-original"]
            } else {
                vec!["legacy-original", "legacy-owner"]
            };
            let messages = targets
                .iter()
                .map(|target| {
                    let to = AgentId::new(*target).unwrap();
                    poem_agent::PendingAgentMessageInput {
                        message_id: super::channel_recipient_message_id(legacy_digest, &to),
                        to,
                        content: content.clone(),
                    }
                })
                .collect::<Vec<_>>();
            let event = format!("agent-channel-post-event:{legacy_digest}");
            if retain {
                handles
                    .control_plane
                    .queue_topic_post(
                        event,
                        topic,
                        sender_id.as_ref().unwrap(),
                        legacy_digest,
                        &content,
                        messages,
                    )
                    .unwrap();
            } else {
                handles
                    .control_plane
                    .queue_topic_batch(event, topic, sender_id.as_ref(), messages)
                    .unwrap();
            }
            handles
                .control_plane
                .unsubscribe_topic(
                    "leave-original",
                    &AgentId::new("legacy-original").unwrap(),
                    topic,
                )
                .unwrap();
            handles
                .control_plane
                .subscribe_topic("join-later", &AgentId::new("legacy-later").unwrap(), topic)
                .unwrap();
            let restored =
                super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
            let mut context = crate::CliContext::snapshot();
            context.agent_worker_name = sender.map(str::to_string);
            let tool = super::PostAgentChannelTool(
                restored.clone(),
                super::AgentToolScope::for_context(&context).unwrap(),
            );
            let invocation = ToolUse::new(
                ToolUseId::new("legacy-post-call").unwrap(),
                "PostAgentChannel",
                serde_json::json!({"channel_id":topic,"message":"legacy report"}).to_string(),
            )
            .unwrap();
            let journal_before = std::fs::read(restored.supervisor.journal_path()).unwrap();
            let result = tool.execute(&invocation).unwrap();
            let result: serde_json::Value = serde_json::from_str(&result.result.content).unwrap();
            assert_eq!(
                result["post_id"], legacy_digest,
                "must recognize the original V1 fixture"
            );
            assert_eq!(result["retained_outgoing_copy"], retain);
            assert_eq!(result["queued_count"], targets.len());
            assert_eq!(
                std::fs::read(restored.supervisor.journal_path()).unwrap(),
                journal_before,
                "recovering V1 acceptance must not migrate or rewrite the journal"
            );
            let later = restored
                .supervisor
                .snapshot()
                .unwrap()
                .runs
                .into_iter()
                .find(|run| run.spec.id.as_str() == "legacy-later")
                .unwrap();
            assert!(later.pending_message_history.is_empty());
            let archived = restored
                .supervisor
                .snapshot()
                .unwrap()
                .channel_archive_posts;
            assert_eq!(archived.len(), 1);
            assert_eq!(
                archived[0].delivery.as_ref().unwrap().recipients.len(),
                targets.len()
            );
            // Real production recovery must continue returning V1 acceptance
            // when retention removes every original mailbox/outbox copy.
            restored
                .supervisor
                .commit("remove-legacy-copies", "retention-test", |orch| {
                    let mut next = orch.snapshot();
                    for run in &mut next.runs {
                        run.pending_message_history.clear();
                        run.pending_messages.clear();
                        run.outbox.clear();
                    }
                    *orch = poem_agent::AgentOrchestrator::from_snapshot(next)?;
                    Ok(())
                })
                .unwrap();
            let reopened =
                super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
            let before = std::fs::read(reopened.supervisor.journal_path()).unwrap();
            let replay = super::PostAgentChannelTool(reopened.clone(), tool.1.clone())
                .execute(&invocation)
                .unwrap();
            let replay: serde_json::Value = serde_json::from_str(&replay.result.content).unwrap();
            assert_eq!(replay["post_id"], legacy_digest);
            assert_eq!(replay["queued_count"], targets.len());
            assert_eq!(replay["retained_outgoing_copy"], retain);
            assert_eq!(replay["retained_archive_copy"], true);
            assert_eq!(
                std::fs::read(reopened.supervisor.journal_path()).unwrap(),
                before
            );
            let read_call = ToolUse::new(
                ToolUseId::generated(),
                "ReadAgentChannel",
                serde_json::json!({"channel_id":topic,"post_id":legacy_digest}).to_string(),
            )
            .unwrap();
            let read = super::ReadAgentChannelTool(reopened, tool.1.clone())
                .execute(&read_call)
                .unwrap();
            let read: serde_json::Value = serde_json::from_str(&read.result.content).unwrap();
            assert_eq!(read["messages"][0]["message"], "legacy report");
            assert_eq!(read["messages"][0]["recipient_count"], targets.len());
            if targets.is_empty() {
                assert!(
                    read["messages"][0]
                        .get("unavailable_receipt_count")
                        .is_none()
                );
            } else {
                assert_eq!(
                    read["messages"][0]["unavailable_receipt_count"],
                    targets.len()
                );
            }
        }
    }

    #[test]
    fn channel_post_replay_keeps_original_recipients_after_membership_changes() {
        for agent_publisher in [false, true] {
            let root = tempfile::tempdir().unwrap();
            let session =
                SessionId::new(format!("channel-retry-{}", uuid::Uuid::new_v4())).unwrap();
            let handles =
                super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
            for name in ["retry-owner", "original-recipient", "later-recipient"] {
                handles
                    .control_plane
                    .launch(
                        format!("launch-{name}"),
                        None,
                        AgentSpec {
                            id: AgentId::new(name).unwrap(),
                            role: "reviewer".into(),
                            prompt: "private".into(),
                            background: true,
                            capabilities: Vec::new(),
                            subscriptions: Vec::new(),
                            max_runtime_secs: None,
                            max_message_rounds: None,
                        },
                    )
                    .unwrap();
            }
            let main_scope =
                super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
            let call = |name: &str, input: serde_json::Value| {
                ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
            };
            let created=super::CreateAgentChannelTool(handles.clone(),main_scope.clone())
                .execute(&call("CreateAgentChannel",serde_json::json!({"name":"retry","agent_ids":["retry-owner","original-recipient"]}))).unwrap();
            let created: serde_json::Value = serde_json::from_str(&created.result.content).unwrap();
            let topic = created["channel_id"].as_str().unwrap();
            let mut context = crate::CliContext::snapshot();
            if agent_publisher {
                context.agent_worker_name = Some("retry-owner".into());
            }
            let scope = super::AgentToolScope::for_context(&context).unwrap();
            let post_call = call(
                "PostAgentChannel",
                serde_json::json!({"channel_id":topic,"message":"one logical request"}),
            );
            let first = super::PostAgentChannelTool(handles.clone(), scope.clone())
                .execute(&post_call)
                .unwrap();
            super::UnsubscribeAgentChannelTool(handles.clone(), main_scope.clone())
                .execute(&call(
                    "UnsubscribeAgentChannel",
                    serde_json::json!({"channel_id":topic,"agent_id":"original-recipient"}),
                ))
                .unwrap();
            super::SubscribeAgentChannelTool(handles.clone(), main_scope.clone())
                .execute(&call(
                    "SubscribeAgentChannel",
                    serde_json::json!({"channel_id":topic,"agent_id":"later-recipient"}),
                ))
                .unwrap();
            let restored =
                super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
            let first_result: serde_json::Value =
                serde_json::from_str(&first.result.content).unwrap();
            let stable_post_id = first_result["post_id"].as_str().unwrap();
            let later_id = AgentId::new("later-recipient").unwrap();
            let mut later_wake = restored.control_plane.subscribe_mailbox(&later_id);
            let content = format!(
                "[Agent channel #{topic} from {}]\none logical request",
                if agent_publisher {
                    "retry-owner"
                } else {
                    "main"
                }
            );
            let speculative = vec![poem_agent::PendingAgentMessageInput {
                message_id: super::channel_recipient_message_id(stable_post_id, &later_id),
                to: later_id.clone(),
                content: content.clone(),
            }];
            // Simulate a competing publisher that captured the new membership
            // before observing the first commit. It must lose without notifying
            // speculative recipients or changing the committed result.
            let duplicate_event = format!("agent-channel-post-event:{stable_post_id}");
            if agent_publisher {
                restored
                    .control_plane
                    .queue_topic_post(
                        duplicate_event,
                        topic,
                        &AgentId::new("retry-owner").unwrap(),
                        stable_post_id,
                        content,
                        speculative,
                    )
                    .unwrap();
            } else {
                restored
                    .control_plane
                    .queue_topic_batch(duplicate_event, topic, None, speculative)
                    .unwrap();
            }
            assert!(!later_wake.wait_timeout(std::time::Duration::ZERO));
            let replay = super::PostAgentChannelTool(restored.clone(), scope.clone())
                .execute(&post_call)
                .unwrap();
            assert_eq!(
                replay.result.content, first.result.content,
                "the same logical call must return its original post and receipts after membership changes (Agent publisher={agent_publisher})"
            );
            let snapshot = restored.supervisor.snapshot().unwrap();
            let later = snapshot
                .runs
                .iter()
                .find(|run| run.spec.id.as_str() == "later-recipient")
                .unwrap();
            assert!(
                later.pending_message_history.is_empty(),
                "a retry must not silently notify a newly joined member"
            );
            let read = super::ReadAgentChannelTool(restored.clone(), main_scope)
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic}),
                ))
                .unwrap();
            let read: serde_json::Value = serde_json::from_str(&read.result.content).unwrap();
            assert_eq!(read["total_posts"], 1);
            restored
                .control_plane
                .subscribe_topic(
                    "join-other-retry-channel",
                    &AgentId::new("retry-owner").unwrap(),
                    "channel-other",
                )
                .unwrap();
            let before_conflict = std::fs::read(restored.supervisor.journal_path()).unwrap();
            for changed in [
                serde_json::json!({"channel_id":topic,"message":"changed body"}),
                serde_json::json!({"channel_id":topic,"message":"one logical request","reply_to":first_result["post_id"]}),
                serde_json::json!({"channel_id":"channel-other","message":"one logical request"}),
            ] {
                let conflict = ToolUse::new(
                    post_call.id.clone(),
                    "PostAgentChannel",
                    changed.to_string(),
                )
                .unwrap();
                let error = super::PostAgentChannelTool(restored.clone(), scope.clone())
                    .execute(&conflict)
                    .unwrap_err();
                assert!(error.to_string().contains("different input"), "{error}");
                assert_eq!(
                    std::fs::read(restored.supervisor.journal_path()).unwrap(),
                    before_conflict
                );
            }
            let fresh_call = ToolUse::new(
                ToolUseId::generated(),
                "PostAgentChannel",
                post_call.input_json.clone(),
            )
            .unwrap();
            let fresh = super::PostAgentChannelTool(restored.clone(), scope.clone())
                .execute(&fresh_call)
                .unwrap();
            let fresh: serde_json::Value = serde_json::from_str(&fresh.result.content).unwrap();
            assert_ne!(
                fresh["post_id"], first_result["post_id"],
                "a new invocation can intentionally repeat the same text"
            );
            assert!(
                fresh["recipients"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|receipt| receipt["agent_id"] == "later-recipient")
            );
            assert!(
                fresh["recipients"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|receipt| receipt["agent_id"] != "original-recipient")
            );
            if agent_publisher {
                restored
                    .control_plane
                    .unsubscribe_topic(
                        "revoke-retry-owner",
                        &AgentId::new("retry-owner").unwrap(),
                        topic,
                    )
                    .unwrap();
                assert!(
                    super::PostAgentChannelTool(restored.clone(), scope)
                        .execute(&post_call)
                        .is_err(),
                    "replay lookup must not bypass current publisher authorization"
                );
            } else {
                for name in ["retry-owner", "later-recipient"] {
                    restored
                        .control_plane
                        .unsubscribe_topic(
                            format!("leave-{name}"),
                            &AgentId::new(name).unwrap(),
                            topic,
                        )
                        .unwrap();
                }
                let tool = super::PostAgentChannelTool(restored.clone(), scope);
                assert_eq!(
                    tool.execute(&post_call).unwrap().result.content,
                    first.result.content,
                    "a prior main-conversation acceptance remains recoverable with no active recipients"
                );
                assert!(tool.execute(&call("PostAgentChannel",serde_json::json!({"channel_id":topic,"message":"new undeliverable message"}))).is_err());
            }
        }
    }

    #[test]
    fn lone_child_can_report_to_main_without_self_delivery_and_retains_history_after_leaving() {
        let root = tempfile::tempdir().unwrap();
        let session =
            SessionId::new(format!("lone-child-report-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        for name in ["lone-child", "channel-outsider"] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let main_scope =
            super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let created = super::CreateAgentChannelTool(handles.clone(), main_scope.clone())
            .execute(&call(
                "CreateAgentChannel",
                serde_json::json!({"name":"reports","agent_ids":["lone-child"]}),
            ))
            .unwrap();
        let created: serde_json::Value = serde_json::from_str(&created.result.content).unwrap();
        let topic = created["channel_id"].as_str().unwrap().to_string();
        let child = AgentId::new("lone-child").unwrap();
        let mut worker = handles.control_plane.subscribe_mailbox(&child);
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some(child.as_str().into());
        let child_scope = super::AgentToolScope::for_context(&context).unwrap();
        let waiting_handles = handles.clone();
        let waiting_scope = main_scope.clone();
        let wait_call = call(
            "ReadAgentChannel",
            serde_json::json!({"channel_id":topic,"timeout_ms":3000}),
        );
        let waiting = std::thread::spawn(move || {
            super::ReadAgentChannelTool(waiting_handles, waiting_scope).execute(&wait_call)
        });
        let writer = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let poster = super::PostAgentChannelTool(writer.clone(), child_scope.clone());
        let post_call = call(
            "PostAgentChannel",
            serde_json::json!({"channel_id":topic,"message":"子 Agent 已完成阶段检查"}),
        );
        let posted = poster.execute(&post_call).unwrap();
        assert_eq!(
            poster.execute(&post_call).unwrap().result.content,
            posted.result.content,
            "tool replay retains exactly one outgoing post"
        );
        let posted: serde_json::Value = serde_json::from_str(&posted.result.content).unwrap();
        assert_eq!(posted["queued_count"], 0);
        assert!(posted["recipients"].as_array().unwrap().is_empty());
        let observed = waiting.join().unwrap().unwrap();
        let observed: serde_json::Value = serde_json::from_str(&observed.result.content).unwrap();
        assert_eq!(observed["timed_out"], false);
        assert_eq!(
            observed["messages"][0]["message"],
            "子 Agent 已完成阶段检查"
        );
        assert_eq!(observed["messages"][0]["post_id"], posted["post_id"]);
        for field in ["recipient_count", "delivery_attempts", "acknowledged_count"] {
            assert_eq!(observed["messages"][0][field], 0);
        }
        assert!(worker.is_current());
        assert!(
            !worker.wait_timeout(std::time::Duration::ZERO),
            "publishing an outgoing report must not wake its own worker"
        );
        assert!(
            handles
                .control_plane
                .lease_next_pending("lone-child-check-empty", &child)
                .unwrap()
                .is_none()
        );
        let run = handles
            .supervisor
            .snapshot()
            .unwrap()
            .runs
            .into_iter()
            .find(|run| run.spec.id == child)
            .unwrap();
        assert_eq!(run.outbox.len(), 1);
        assert!(run.pending_message_history.is_empty());
        let leave = super::UnsubscribeAgentChannelTool(writer.clone(), child_scope.clone());
        leave
            .execute(&call(
                "UnsubscribeAgentChannel",
                serde_json::json!({"channel_id":topic}),
            ))
            .unwrap();
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let listed = super::ListAgentChannelsTool(restored.clone(), child_scope.clone())
            .execute(&call("ListAgentChannels", serde_json::json!({})))
            .unwrap();
        let listed: serde_json::Value = serde_json::from_str(&listed.result.content).unwrap();
        assert_eq!(listed["channels"][0]["archived"], true);
        assert_eq!(listed["channels"][0]["historical_member_count"], 1);
        let read_call = call(
            "ReadAgentChannel",
            serde_json::json!({"channel_id":topic,"post_id":posted["post_id"]}),
        );
        let history = super::ReadAgentChannelTool(restored.clone(), child_scope.clone())
            .execute(&read_call)
            .unwrap();
        let history: serde_json::Value = serde_json::from_str(&history.result.content).unwrap();
        assert_eq!(history["messages"][0]["post_id"], posted["post_id"]);
        assert!(
            poster
                .execute(&call(
                    "PostAgentChannel",
                    serde_json::json!({"channel_id":topic,"message":"revoked"})
                ))
                .is_err()
        );
        context.agent_worker_name = Some("channel-outsider".into());
        let outsider_scope = super::AgentToolScope::for_context(&context).unwrap();
        assert!(
            super::ReadAgentChannelTool(restored.clone(), outsider_scope.clone())
                .execute(&read_call)
                .is_err()
        );
        assert!(
            super::SubscribeAgentChannelTool(restored.clone(), outsider_scope)
                .execute(&call(
                    "SubscribeAgentChannel",
                    serde_json::json!({"channel_id":topic})
                ))
                .is_err()
        );
        // The author can rejoin based on its durable outgoing copy and reply to it.
        super::SubscribeAgentChannelTool(restored.clone(), child_scope.clone())
            .execute(&call(
                "SubscribeAgentChannel",
                serde_json::json!({"channel_id":topic}),
            ))
            .unwrap();
        super::PostAgentChannelTool(restored.clone(),child_scope.clone())
            .execute(&call("PostAgentChannel",serde_json::json!({"channel_id":topic,"message":"补充结果","reply_to":posted["post_id"]}))).unwrap();
        let thread = super::ReadAgentChannelTool(restored.clone(), main_scope)
            .execute(&call(
                "ReadAgentChannel",
                serde_json::json!({"channel_id":topic,"thread_root":posted["post_id"]}),
            ))
            .unwrap();
        let thread: serde_json::Value = serde_json::from_str(&thread.result.content).unwrap();
        assert_eq!(thread["total_posts"], 2);
        assert_eq!(thread["messages"][1]["reply_to"], posted["post_id"]);
        restored
            .control_plane
            .complete("finish-lone-publisher", &child, None)
            .unwrap();
        assert!(
            super::PostAgentChannelTool(restored, child_scope)
                .execute(&post_call)
                .is_err(),
            "terminal identity cannot publish a new post"
        );
    }

    #[test]
    fn channel_description_tools_enforce_scope_retries_and_byte_limits() {
        let root = tempfile::tempdir().unwrap();
        let session =
            SessionId::new(format!("channel-descriptions-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let mut context = crate::CliContext::snapshot();
        let scope = super::AgentToolScope::for_context(&context).unwrap();
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let output = |execution: poem_tools::ToolExecution| {
            serde_json::from_str::<serde_json::Value>(&execution.result.content).unwrap()
        };
        let upsert = super::UpsertAgentChannelTool(handles.clone(), scope.clone());
        let first_call = call(
            "UpsertAgentChannel",
            serde_json::json!({"channel_id":"channel-purpose", "description":"主子 Agent 的设计讨论🦀"}),
        );
        assert!(!upsert.is_read_only(&first_call));
        assert!(upsert.requires_permission(&first_call));
        let first = output(upsert.execute(&first_call).unwrap());
        assert_eq!(first["created_by"], serde_json::json!({"kind":"main"}));
        assert!(first["created_at_ms"].as_u64().is_some());
        assert!(handles.supervisor.snapshot().unwrap().runs.is_empty());
        let listed = output(
            super::ListAgentChannelsTool(handles.clone(), scope.clone())
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        assert_eq!(listed["channels"][0]["description"], first["description"]);
        assert_eq!(
            listed["channels"][0]["created_at_ms"],
            first["created_at_ms"]
        );
        for name in ["purpose-child", "purpose-outsider"] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        handles
            .control_plane
            .subscribe_topic(
                "purpose-invite",
                &AgentId::new("purpose-child").unwrap(),
                "channel-purpose",
            )
            .unwrap();
        context.agent_worker_name = Some("purpose-child".into());
        let child_scope = super::AgentToolScope::for_context(&context).unwrap();
        let child_tool = super::UpsertAgentChannelTool(handles.clone(), child_scope.clone());
        let edit = call(
            "UpsertAgentChannel",
            serde_json::json!({"channel_id":"channel-purpose", "description":"child agreement"}),
        );
        let before = handles.supervisor.snapshot().unwrap();
        let accepted = output(child_tool.execute(&edit).unwrap());
        assert_eq!(accepted["created_by"], first["created_by"]);
        assert_eq!(accepted["created_at_ms"], first["created_at_ms"]);
        let cleared = output(
            upsert
                .execute(&call(
                    "UpsertAgentChannel",
                    serde_json::json!({"channel_id":"channel-purpose", "description":""}),
                ))
                .unwrap(),
        );
        assert_eq!(cleared["description"], "");
        let after = handles.supervisor.snapshot().unwrap();
        assert_eq!(before.runs, after.runs);
        assert_eq!(before.events, after.events);
        assert_eq!(output(upsert.execute(&first_call).unwrap()), first);
        assert_eq!(output(child_tool.execute(&edit).unwrap()), accepted);
        let changed = ToolUse::new(
            edit.id.clone(),
            "UpsertAgentChannel",
            r#"{"channel_id":"channel-purpose","description":"changed replay"}"#,
        )
        .unwrap();
        assert!(
            child_tool
                .execute(&changed)
                .unwrap_err()
                .to_string()
                .contains("different input")
        );
        context.agent_worker_name = Some("purpose-outsider".into());
        let outsider = super::UpsertAgentChannelTool(
            handles.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        let bytes = std::fs::read(handles.supervisor.journal_path()).unwrap();
        assert!(
            outsider
                .execute(&call(
                    "UpsertAgentChannel",
                    serde_json::json!({"channel_id":"channel-purpose", "description":"intrusion"})
                ))
                .is_err()
        );
        for input in [
            serde_json::json!({"channel_id":"channel-purpose", "description":"中".repeat(171)}),
            serde_json::json!({"channel_id":"channel-purpose", "description":"spoof", "sender":"main"}),
            serde_json::json!({"channel_id":"invalid topic", "description":"invalid"}),
            serde_json::json!({"channel_id":"channel-purpose"}),
        ] {
            assert!(upsert.execute(&call("UpsertAgentChannel", input)).is_err());
        }
        assert_eq!(
            std::fs::read(handles.supervisor.journal_path()).unwrap(),
            bytes
        );
        handles
            .control_plane
            .unsubscribe_topic(
                "purpose-revoke",
                &AgentId::new("purpose-child").unwrap(),
                "channel-purpose",
            )
            .unwrap();
        assert!(child_tool.execute(&edit).is_err());
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let listed = output(
            super::ListAgentChannelsTool(restored.clone(), scope.clone())
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        assert_eq!(listed["channels"][0]["description"], "");
        assert_eq!(
            listed["channels"][0]["created_at_ms"],
            first["created_at_ms"]
        );
        poem_session::root_registry::advance_generation(&handles.owner_session_id).unwrap();
        assert!(upsert.execute(&first_call).is_err());
    }

    #[test]
    fn empty_registered_channels_keep_acl_without_posts_or_active_members() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("empty-registered-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let output = |execution: poem_tools::ToolExecution| {
            serde_json::from_str::<serde_json::Value>(&execution.result.content).unwrap()
        };
        let create = call(
            "CreateAgentChannel",
            serde_json::json!({"name":"main-only"}),
        );
        let created = output(
            super::CreateAgentChannelTool(handles.clone(), scope.clone())
                .execute(&create)
                .unwrap(),
        );
        assert_eq!(created["member_count"], 0);
        let topic = created["channel_id"].as_str().unwrap().to_string();
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let before = std::fs::read(restored.supervisor.journal_path()).unwrap();
        let directory = output(
            super::ListAgentChannelsTool(restored.clone(), scope.clone())
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        assert_eq!(directory["count"], 1);
        assert_eq!(directory["channels"][0]["active_member_count"], 0);
        assert_eq!(directory["channels"][0]["historical_member_count"], 0);
        assert_eq!(directory["channels"][0]["archived"], true);
        let reader = super::ReadAgentChannelTool(restored.clone(), scope.clone());
        for view in ["posts", "threads"] {
            let empty = output(
                reader
                    .execute(&call(
                        "ReadAgentChannel",
                        serde_json::json!({"channel_id":topic,"view":view}),
                    ))
                    .unwrap(),
            );
            assert!(
                empty[if view == "threads" {
                    "threads"
                } else {
                    "messages"
                }]
                .as_array()
                .unwrap()
                .is_empty()
            );
        }
        assert_eq!(
            std::fs::read(restored.supervisor.journal_path()).unwrap(),
            before,
            "listing/reading an empty channel never writes"
        );
        let publisher = super::PostAgentChannelTool(restored.clone(), scope.clone());
        assert!(publisher.execute(&call("PostAgentChannel",serde_json::json!({"channel_id":topic,"message":"no implicit notification fallback"}))).is_err());
        let posted = output(
            publisher
                .execute(&call(
                    "PostAgentChannel",
                    serde_json::json!({"channel_id":topic,"message":"主会话草稿🦀","notify":false}),
                ))
                .unwrap(),
        );
        assert_eq!(posted["queued_count"], 0);
        assert!(restored.supervisor.snapshot().unwrap().runs.is_empty());
        assert_eq!(
            output(
                super::CreateAgentChannelTool(restored.clone(), scope.clone())
                    .execute(&create)
                    .unwrap()
            ),
            created
        );
        for name in ["channel-invitee", "channel-stranger"] {
            restored
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some("channel-invitee".into());
        let invitee_scope = super::AgentToolScope::for_context(&context).unwrap();
        let subscribe = call(
            "SubscribeAgentChannel",
            serde_json::json!({"channel_id":topic}),
        );
        let invitee_reader = super::ReadAgentChannelTool(restored.clone(), invitee_scope.clone());
        assert!(
            invitee_reader
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic})
                ))
                .is_err()
        );
        assert!(
            super::SubscribeAgentChannelTool(restored.clone(), invitee_scope.clone())
                .execute(&subscribe)
                .is_err(),
            "known zero-reader channel cannot be claimed as an unknown new topic"
        );
        let hidden = output(
            super::ListAgentChannelsTool(restored.clone(), invitee_scope.clone())
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        assert_eq!(hidden["count"], 0);
        super::SubscribeAgentChannelTool(restored.clone(), scope.clone())
            .execute(&call(
                "SubscribeAgentChannel",
                serde_json::json!({"channel_id":topic,"agent_id":"channel-invitee"}),
            ))
            .unwrap();
        let history = output(
            invitee_reader
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic}),
                ))
                .unwrap(),
        );
        assert_eq!(
            history["messages"][0]["message"], "主会话草稿🦀",
            "invited readers may read posts stored before any readers existed"
        );
        super::UnsubscribeAgentChannelTool(restored.clone(), invitee_scope.clone())
            .execute(&call(
                "UnsubscribeAgentChannel",
                serde_json::json!({"channel_id":topic}),
            ))
            .unwrap();
        assert_eq!(
            output(
                invitee_reader
                    .execute(&call(
                        "ReadAgentChannel",
                        serde_json::json!({"channel_id":topic})
                    ))
                    .unwrap()
            )["total_posts"],
            1
        );
        super::SubscribeAgentChannelTool(restored.clone(), invitee_scope.clone())
            .execute(&subscribe)
            .unwrap();
        // This second channel loses all subscriptions before its very first post.
        let other = output(
            super::CreateAgentChannelTool(restored.clone(), scope.clone())
                .execute(&call(
                    "CreateAgentChannel",
                    serde_json::json!({"name":"before-post","agent_ids":["channel-invitee"]}),
                ))
                .unwrap(),
        );
        let other = other["channel_id"].as_str().unwrap();
        super::UnsubscribeAgentChannelTool(restored.clone(), invitee_scope.clone())
            .execute(&call(
                "UnsubscribeAgentChannel",
                serde_json::json!({"channel_id":other}),
            ))
            .unwrap();
        let reopened =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let former = super::ReadAgentChannelTool(reopened.clone(), invitee_scope.clone());
        assert_eq!(
            output(
                former
                    .execute(&call(
                        "ReadAgentChannel",
                        serde_json::json!({"channel_id":other})
                    ))
                    .unwrap()
            )["total_posts"],
            0
        );
        super::PostAgentChannelTool(reopened.clone(),scope.clone()).execute(&call("PostAgentChannel",serde_json::json!({"channel_id":other,"message":"first after unsubscribe","notify":false}))).unwrap();
        assert_eq!(
            output(
                former
                    .execute(&call(
                        "ReadAgentChannel",
                        serde_json::json!({"channel_id":other})
                    ))
                    .unwrap()
            )["messages"][0]["message"],
            "first after unsubscribe"
        );
        context.agent_worker_name = Some("channel-stranger".into());
        let stranger_scope = super::AgentToolScope::for_context(&context).unwrap();
        assert!(
            super::ReadAgentChannelTool(reopened.clone(), stranger_scope.clone())
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":other})
                ))
                .is_err()
        );
        assert!(
            super::SubscribeAgentChannelTool(reopened.clone(), stranger_scope)
                .execute(&call(
                    "SubscribeAgentChannel",
                    serde_json::json!({"channel_id":other})
                ))
                .is_err()
        );
        let final_view = output(
            super::ListAgentChannelsTool(reopened.clone(), scope.clone())
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        let empty_channel = final_view["channels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["channel_id"] == other)
            .unwrap();
        assert_eq!(empty_channel["active_member_count"], 0);
        assert_eq!(empty_channel["historical_member_count"], 1);
        poem_session::root_registry::advance_generation(&reopened.owner_session_id).unwrap();
        assert!(
            super::CreateAgentChannelTool(reopened, scope)
                .execute(&call(
                    "CreateAgentChannel",
                    serde_json::json!({"name":"stale"})
                ))
                .is_err()
        );
    }

    #[test]
    fn notifying_archive_preserves_scoped_history_and_original_receipts_without_mailbox_copies() {
        let root = tempfile::tempdir().unwrap();
        let session =
            SessionId::new(format!("notifying-archive-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let manager = AgentId::new("archive-manager").unwrap();
        for (name, parent) in [
            ("archive-manager", None),
            ("archive-reader", Some(&manager)),
            ("archive-author", None),
            ("archive-stranger", None),
        ] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    parent,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "worker".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let mut context = crate::CliContext::snapshot();
        let scope = super::AgentToolScope::for_context(&context).unwrap();
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let output = |execution: poem_tools::ToolExecution| {
            serde_json::from_str::<serde_json::Value>(&execution.result.content).unwrap()
        };
        let channel = output(super::CreateAgentChannelTool(handles.clone(),scope.clone()).execute(&call("CreateAgentChannel",serde_json::json!({"name":"archive","agent_ids":["archive-author","archive-reader"]}))).unwrap());
        let topic = channel["channel_id"].as_str().unwrap();
        let publisher = super::PostAgentChannelTool(handles.clone(), scope.clone());
        let root_call = call(
            "PostAgentChannel",
            serde_json::json!({"channel_id":topic,"message":"完整🦀讨论"}),
        );
        let accepted = output(publisher.execute(&root_call).unwrap());
        assert_eq!(accepted["queued_count"], 2);
        assert_eq!(accepted["retained_archive_copy"], true);
        let author = AgentId::new("archive-author").unwrap();
        let leased = handles
            .control_plane
            .lease_next_pending("archive-lease-author", &author)
            .unwrap()
            .unwrap();
        handles
            .control_plane
            .ack_pending("archive-ack-author", &author, &leased.message_id)
            .unwrap();
        let query = call("ReadAgentChannel", serde_json::json!({"channel_id":topic}));
        let reader = super::ReadAgentChannelTool(handles.clone(), scope.clone());
        let full = output(reader.execute(&query).unwrap());
        assert_eq!(
            full["total_posts"], 1,
            "archive/mailbox copies collapse into one post"
        );
        assert_eq!(full["messages"][0]["recipient_count"], 2);
        assert_eq!(full["messages"][0]["acknowledged_count"], 1);
        assert!(full["messages"][0].get("delivery_mode").is_none());
        assert!(
            full["messages"][0]
                .get("unavailable_receipt_count")
                .is_none()
        );
        context.agent_worker_name = Some("archive-manager".into());
        let manager_scope = super::AgentToolScope::for_context(&context).unwrap();
        let parent_read = super::ReadAgentChannelTool(handles.clone(), manager_scope.clone());
        let parent = output(parent_read.execute(&query).unwrap());
        assert_eq!(
            parent["messages"][0]["recipient_count"], 1,
            "a nonmember manager observes only descendant receipts"
        );
        assert_eq!(
            parent["messages"][0]["acknowledged_count"], 0,
            "an unrelated branch's ack must not leak through the archive"
        );
        context.agent_worker_name = Some("archive-author".into());
        let author_scope = super::AgentToolScope::for_context(&context).unwrap();
        let child_publisher = super::PostAgentChannelTool(handles.clone(), author_scope.clone());
        let reply_call = call(
            "PostAgentChannel",
            serde_json::json!({"channel_id":topic,"message":"author report","reply_to":accepted["post_id"]}),
        );
        let reply = output(child_publisher.execute(&reply_call).unwrap());
        assert_eq!(reply["queued_count"], 1);
        assert_eq!(reply["retained_outgoing_copy"], true);
        assert_eq!(reply["retained_archive_copy"], true);
        publisher.execute(&call("PostAgentChannel",serde_json::json!({"channel_id":topic,"message":"quiet evidence","reply_to":reply["post_id"],"notify":false}))).unwrap();
        let before = handles.supervisor.snapshot().unwrap();
        handles
            .supervisor
            .commit("remove-mailbox-copies", "test-retention", |orchestrator| {
                let mut snapshot = orchestrator.snapshot();
                for run in &mut snapshot.runs {
                    run.pending_message_history.clear();
                    run.pending_messages.clear();
                    run.outbox.clear();
                }
                *orchestrator = poem_agent::AgentOrchestrator::from_snapshot(snapshot)?;
                Ok(())
            })
            .unwrap();
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let restored_publisher = super::PostAgentChannelTool(restored.clone(), scope.clone());
        let restored_reader = super::ReadAgentChannelTool(restored.clone(), scope.clone());
        let bytes = std::fs::read(restored.supervisor.journal_path()).unwrap();
        assert_eq!(
            output(restored_publisher.execute(&root_call).unwrap()),
            accepted
        );
        assert_eq!(
            output(
                super::PostAgentChannelTool(restored.clone(), author_scope)
                    .execute(&reply_call)
                    .unwrap()
            ),
            reply
        );
        let history = output(restored_reader.execute(&query).unwrap());
        assert_eq!(history["total_posts"], 3);
        assert_eq!(history["messages"][0]["message"], "完整🦀讨论");
        assert_eq!(history["messages"][0]["recipient_count"], 2);
        assert_eq!(history["messages"][0]["unavailable_receipt_count"], 2);
        assert_eq!(
            history["messages"][0]["receipt_observation_complete"],
            false
        );
        assert_eq!(history["messages"][2]["delivery_mode"], "silent");
        let parent = output(
            super::ReadAgentChannelTool(restored.clone(), manager_scope)
                .execute(&query)
                .unwrap(),
        );
        assert_eq!(parent["messages"][0]["recipient_count"], 1);
        assert_eq!(parent["messages"][0]["unavailable_receipt_count"], 1);
        let segment=output(restored_reader.execute(&call("ReadAgentChannel",serde_json::json!({"channel_id":topic,"post_id":accepted["post_id"],"offset_chars":2,"limit_chars":1}))).unwrap());
        assert_eq!(segment["messages"][0]["message"], "🦀");
        let directory = output(
            restored_reader
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"view":"threads","query":"quiet"}),
                ))
                .unwrap(),
        );
        assert_eq!(directory["total_threads"], 1);
        assert_eq!(directory["threads"][0]["post_count"], 3);
        assert_eq!(directory["threads"][0]["incomplete_root"], false);
        assert_eq!(
            directory["threads"][0]["root_post"]["unavailable_receipt_count"],
            2
        );
        context.agent_worker_name = Some("archive-stranger".into());
        assert!(
            super::ReadAgentChannelTool(
                restored.clone(),
                super::AgentToolScope::for_context(&context).unwrap()
            )
            .execute(&query)
            .is_err()
        );
        assert_eq!(
            std::fs::read(restored.supervisor.journal_path()).unwrap(),
            bytes,
            "archive reads/retries never revive mailbox copies or wake workers"
        );
        assert_eq!(
            restored
                .supervisor
                .snapshot()
                .unwrap()
                .channel_archive_posts,
            before.channel_archive_posts
        );
        restored
            .supervisor
            .commit("archive-without-agents", "test-retention", |orchestrator| {
                let mut snapshot = orchestrator.snapshot();
                snapshot.runs.clear();
                snapshot.events.clear();
                *orchestrator = poem_agent::AgentOrchestrator::from_snapshot(snapshot)?;
                Ok(())
            })
            .unwrap();
        assert_eq!(
            output(restored_reader.execute(&query).unwrap())["total_posts"],
            3
        );
        assert_eq!(
            output(restored_publisher.execute(&root_call).unwrap()),
            accepted
        );
        restored
            .supervisor
            .commit(
                "corrupt-archive-identity",
                "test-corruption",
                |orchestrator| {
                    let mut snapshot = orchestrator.snapshot();
                    let post = &mut snapshot.channel_archive_posts[0];
                    let forged = format!(
                        "agent-channel:{}:{}:{}",
                        post.post_id,
                        author.as_str(),
                        "0".repeat(64)
                    );
                    post.delivery
                        .as_mut()
                        .unwrap()
                        .recipients
                        .insert(author.clone(), forged);
                    *orchestrator = poem_agent::AgentOrchestrator::from_snapshot(snapshot)?;
                    Ok(())
                },
            )
            .unwrap();
        assert!(
            restored_reader
                .execute(&query)
                .unwrap_err()
                .to_string()
                .contains("delivery identity")
        );
        assert!(
            restored_publisher
                .execute(&root_call)
                .unwrap_err()
                .to_string()
                .contains("delivery identity")
        );
    }

    #[test]
    fn silent_and_notifying_channel_calls_with_one_id_cannot_both_commit() {
        let root = tempfile::tempdir().unwrap();
        let session =
            SessionId::new(format!("channel-mode-race-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let agent = AgentId::new("mode-reader").unwrap();
        handles
            .control_plane
            .launch(
                "mode-reader",
                None,
                AgentSpec {
                    id: agent.clone(),
                    role: "reviewer".into(),
                    prompt: "private".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        handles
            .control_plane
            .subscribe_topic("mode-join", &agent, "channel-modes")
            .unwrap();
        let gate = std::sync::Arc::new(std::sync::Barrier::new(2));
        let mut threads = Vec::new();
        for notify in [false, true] {
            let independent =
                super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
            let gate = gate.clone();
            threads.push(std::thread::spawn(move || {
                let scope=super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
                let call=ToolUse::new(ToolUseId::new("same-mode-call").unwrap(),"PostAgentChannel",
                    serde_json::json!({"channel_id":"channel-modes","message":"same report","notify":notify}).to_string()).unwrap();
                gate.wait();
                super::PostAgentChannelTool(independent,scope).execute(&call)
            }));
        }
        let results = threads
            .into_iter()
            .map(|thread| thread.join().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .find_map(|result| result.as_ref().err())
                .unwrap()
                .to_string()
                .contains("different input")
        );
        let snapshot = handles.supervisor.snapshot().unwrap();
        assert_eq!(snapshot.channel_archive_posts.len(), 1);
        assert_eq!(
            snapshot.runs[0].pending_message_history.len(),
            usize::from(snapshot.channel_archive_posts[0].delivery.is_some())
        );
        let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let read = super::ReadAgentChannelTool(handles, scope)
            .execute(
                &ToolUse::new(
                    ToolUseId::generated(),
                    "ReadAgentChannel",
                    r#"{"channel_id":"channel-modes"}"#,
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&read.result.content).unwrap()["total_posts"],
            1
        );
    }

    #[test]
    fn silent_channel_posts_share_retry_identity_and_merge_with_notified_history() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("silent-channel-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        for name in ["silent-author", "silent-reader", "silent-outsider"] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let output = |result: poem_tools::ToolExecution| {
            serde_json::from_str::<serde_json::Value>(&result.result.content).unwrap()
        };
        let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let topic=output(super::CreateAgentChannelTool(handles.clone(),scope.clone()).execute(&call("CreateAgentChannel",
            serde_json::json!({"name":"quiet","agent_ids":["silent-author","silent-reader"]}))).unwrap())["channel_id"].as_str().unwrap().to_string();
        let publisher = super::PostAgentChannelTool(handles.clone(), scope.clone());
        let normal_call = call(
            "PostAgentChannel",
            serde_json::json!({"channel_id":topic,"message":"normal root"}),
        );
        let normal = output(publisher.execute(&normal_call).unwrap());
        assert_eq!(normal["queued_count"], 2);
        let before = handles.supervisor.snapshot().unwrap();
        let quiet_call = call(
            "PostAgentChannel",
            serde_json::json!({"channel_id":topic,"message":"静默🦀报告","notify":false,"reply_to":normal["post_id"]}),
        );
        assert!(publisher.requires_permission(&quiet_call));
        assert!(!publisher.is_read_only(&quiet_call));
        let quiet = output(publisher.execute(&quiet_call).unwrap());
        assert_eq!(quiet["delivery_mode"], "silent");
        assert_eq!(quiet["queued_count"], 0);
        assert_eq!(quiet["retained_archive_copy"], true);
        assert_eq!(quiet["retained_outgoing_copy"], false);
        assert!(quiet["recipients"].as_array().unwrap().is_empty());
        let after = handles.supervisor.snapshot().unwrap();
        assert_eq!(after.runs, before.runs);
        assert_eq!(after.events, before.events);
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some("silent-author".into());
        let author_scope = super::AgentToolScope::for_context(&context).unwrap();
        let child=output(super::PostAgentChannelTool(handles.clone(),author_scope.clone()).execute(&call("PostAgentChannel",
            serde_json::json!({"channel_id":topic,"message":"child quiet evidence","notify":false,"reply_to":quiet["post_id"]}))).unwrap());
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let restored_publisher = super::PostAgentChannelTool(restored.clone(), scope.clone());
        let bytes = std::fs::read(root.path().join("tasks/agent-supervisor.jsonl")).unwrap();
        assert_eq!(
            output(restored_publisher.execute(&quiet_call).unwrap()),
            quiet
        );
        for (original, changed_notify) in [(&quiet_call, true), (&normal_call, false)] {
            let mut input: serde_json::Value = serde_json::from_str(&original.input_json).unwrap();
            input["notify"] = serde_json::json!(changed_notify);
            let conflict =
                ToolUse::new(original.id.clone(), "PostAgentChannel", input.to_string()).unwrap();
            assert!(restored_publisher.execute(&conflict).is_err());
        }
        let mut input: serde_json::Value = serde_json::from_str(&quiet_call.input_json).unwrap();
        input["message"] = serde_json::json!("changed content");
        assert!(
            restored_publisher
                .execute(
                    &ToolUse::new(quiet_call.id.clone(), "PostAgentChannel", input.to_string())
                        .unwrap()
                )
                .is_err()
        );
        assert!(
            restored_publisher
                .execute(&call(
                    "PostAgentChannel",
                    serde_json::json!({"channel_id":topic,"message":"bad","notify":"false"})
                ))
                .is_err()
        );
        assert_eq!(
            std::fs::read(root.path().join("tasks/agent-supervisor.jsonl")).unwrap(),
            bytes
        );
        let reader = super::ReadAgentChannelTool(restored.clone(), scope.clone());
        let history = output(
            reader
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"thread_root":normal["post_id"]}),
                ))
                .unwrap(),
        );
        assert_eq!(history["total_posts"], 3);
        assert_eq!(history["messages"][0]["post_id"], normal["post_id"]);
        assert_eq!(history["messages"][1]["post_id"], quiet["post_id"]);
        assert_eq!(history["messages"][2]["post_id"], child["post_id"]);
        assert_eq!(history["messages"][1]["recipient_count"], 0);
        assert_eq!(history["messages"][1]["delivery_attempts"], 0);
        assert_eq!(history["messages"][1]["acknowledged_count"], 0);
        assert_eq!(history["messages"][1]["delivery_mode"], "silent");
        let part=output(reader.execute(&call("ReadAgentChannel",serde_json::json!({"channel_id":topic,"post_id":quiet["post_id"],"limit_chars":3}))).unwrap());
        assert_eq!(part["messages"][0]["message"], "静默🦀");
        let directory=output(reader.execute(&call("ReadAgentChannel",serde_json::json!({"channel_id":topic,"view":"threads","query":"quiet evidence"}))).unwrap());
        assert_eq!(directory["threads"][0]["reply_count"], 2);
        assert_eq!(
            directory["threads"][0]["latest_post"]["post_id"],
            child["post_id"]
        );
        assert_eq!(
            directory["threads"][0]["latest_post"]["delivery_mode"],
            "silent"
        );
        // A normal reply can target a silent post and retains normal delivery.
        let notified=output(restored_publisher.execute(&call("PostAgentChannel",serde_json::json!({"channel_id":topic,"message":"notify reply","reply_to":child["post_id"]}))).unwrap());
        assert_eq!(notified["queued_count"], 2);
        for agent in ["silent-author", "silent-reader"] {
            super::UnsubscribeAgentChannelTool(handles.clone(), scope.clone())
                .execute(&call(
                    "UnsubscribeAgentChannel",
                    serde_json::json!({"channel_id":topic,"agent_id":agent}),
                ))
                .unwrap();
        }
        assert_eq!(
            output(restored_publisher.execute(&quiet_call).unwrap()),
            quiet,
            "replay is independent of changed membership"
        );
        let late=output(restored_publisher.execute(&call("PostAgentChannel",serde_json::json!({"channel_id":topic,"message":"no active recipients","notify":false}))).unwrap());
        assert_eq!(late["queued_count"], 0);
        let former = output(
            super::ReadAgentChannelTool(restored.clone(), author_scope.clone())
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic}),
                ))
                .unwrap(),
        );
        assert_eq!(former["total_posts"], 5);
        assert!(
            super::PostAgentChannelTool(restored.clone(), author_scope)
                .execute(&call(
                    "PostAgentChannel",
                    serde_json::json!({"channel_id":topic,"message":"revoked","notify":false})
                ))
                .is_err()
        );
        context.agent_worker_name = Some("silent-outsider".into());
        let outsider_scope = super::AgentToolScope::for_context(&context).unwrap();
        assert!(
            super::ReadAgentChannelTool(restored.clone(), outsider_scope.clone())
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic})
                ))
                .is_err()
        );
        assert!(
            super::SubscribeAgentChannelTool(restored.clone(), outsider_scope)
                .execute(&call(
                    "SubscribeAgentChannel",
                    serde_json::json!({"channel_id":topic})
                ))
                .is_err()
        );
        // Ordinary and silent posts survive independently of mailbox retention.
        // Simulate a future purge, without adding a purge API.
        restored
            .supervisor
            .commit("archive-without-runs", "test-retention", |orchestrator| {
                let mut snapshot = orchestrator.snapshot();
                snapshot.runs.clear();
                snapshot.events.clear();
                *orchestrator = poem_agent::AgentOrchestrator::from_snapshot(snapshot)?;
                Ok(())
            })
            .unwrap();
        let archive = output(
            reader
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic}),
                ))
                .unwrap(),
        );
        assert_eq!(archive["total_posts"], 5);
        assert_eq!(archive["messages"][0]["post_id"], normal["post_id"]);
        assert_eq!(archive["messages"][0]["recipient_count"], 2);
        assert_eq!(archive["messages"][0]["unavailable_receipt_count"], 2);
        assert_eq!(
            archive["messages"][0]["receipt_observation_complete"],
            false
        );
        assert!(archive["messages"][0].get("delivery_mode").is_none());
        let partial = output(
            reader
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"view":"threads"}),
                ))
                .unwrap(),
        );
        assert_eq!(partial["total_threads"], 2);
        assert_eq!(partial["threads"][0]["thread_root"], normal["post_id"]);
        assert_eq!(partial["threads"][0]["incomplete_root"], false);
        assert_eq!(partial["threads"][0]["post_count"], 4);
        let listed = output(
            super::ListAgentChannelsTool(restored, scope)
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["channels"][0]["archived"], true);
    }

    #[test]
    fn channel_notification_tools_separate_new_discussions_and_nested_replies_without_changing_membership()
     {
        let root = tempfile::tempdir().unwrap();
        let session =
            SessionId::new(format!("channel-subscriptions-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let manager = AgentId::new("notify-manager").unwrap();
        for (name, parent) in [
            ("notify-manager", None),
            ("notify-worker", Some(&manager)),
            ("notify-peer", None),
        ] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    parent,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "worker".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let output = |execution: poem_tools::ToolExecution| {
            serde_json::from_str::<serde_json::Value>(&execution.result.content).unwrap()
        };
        let mut context = crate::CliContext::snapshot();
        let scope = super::AgentToolScope::for_context(&context).unwrap();
        let created=output(super::CreateAgentChannelTool(handles.clone(),scope.clone()).execute(&call("CreateAgentChannel",serde_json::json!({"name":"subscriptions","agent_ids":["notify-manager","notify-worker","notify-peer"]}))).unwrap());
        let topic = created["channel_id"].as_str().unwrap();
        let poster = super::PostAgentChannelTool(handles.clone(), scope.clone());
        let post = |text: &str, reply: Option<&serde_json::Value>| {
            let mut input = serde_json::json!({"channel_id":topic,"message":text});
            if let Some(reply) = reply {
                input["reply_to"] = reply.clone();
            }
            output(poster.execute(&call("PostAgentChannel", input)).unwrap())
        };
        let first = post("first discussion", None);
        assert_eq!(first["queued_count"], 3);
        let setter = super::SetAgentChannelSubscriptionsTool(handles.clone(), scope.clone());
        let setup = call(
            "SetAgentChannelSubscriptions",
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","channel_posts":false,"thread_roots":[first["post_id"]]}),
        );
        let accepted = output(setter.execute(&setup).unwrap());
        assert_eq!(accepted["membership_changed"], false);
        for (name, channel_posts) in [("notify-manager", true), ("notify-peer", false)] {
            setter.execute(&call("SetAgentChannelSubscriptions",serde_json::json!({"channel_id":topic,"agent_id":name,"channel_posts":channel_posts,"thread_roots":[]}))).unwrap();
        }
        let new_root = post("new discussion", None);
        assert_eq!(new_root["queued_count"], 1);
        assert_eq!(new_root["recipients"][0]["agent_id"], "notify-manager");
        let reply = post("reply for selected worker", Some(&first["post_id"]));
        assert_eq!(reply["queued_count"], 1);
        assert_eq!(reply["recipients"][0]["agent_id"], "notify-worker");
        let nested = post("nested reply for same worker", Some(&reply["post_id"]));
        assert_eq!(nested["queued_count"], 1);
        assert_eq!(nested["recipients"][0]["agent_id"], "notify-worker");
        context.agent_worker_name = Some("notify-worker".into());
        let child_scope = super::AgentToolScope::for_context(&context).unwrap();
        let self_report=output(super::PostAgentChannelTool(handles.clone(),child_scope.clone()).execute(&call("PostAgentChannel",serde_json::json!({"channel_id":topic,"message":"worker continues discussion","reply_to":nested["post_id"]}))).unwrap());
        assert_eq!(self_report["queued_count"], 0);
        assert_eq!(self_report["retained_outgoing_copy"], true);
        let child_setter =
            super::SetAgentChannelSubscriptionsTool(handles.clone(), child_scope.clone());
        for target in ["notify-manager", "notify-peer"] {
            assert!(
                child_setter
                    .execute(&call(
                        "SetAgentChannelSubscriptions",
                        serde_json::json!({"channel_id":topic,"agent_id":target,"mode":"legacy"})
                    ))
                    .is_err()
            );
        }
        let child_listing = output(
            super::ListAgentChannelsTool(handles.clone(), child_scope.clone())
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        let child_settings = child_listing["channels"][0]["notification_subscriptions"]
            .as_array()
            .unwrap();
        assert_eq!(
            child_settings.len(),
            1,
            "same-channel membership does not expose sibling notification preferences"
        );
        assert_eq!(child_settings[0]["agent_id"], "notify-worker");
        assert_eq!(
            child_settings[0]["thread_roots"],
            serde_json::json!([first["post_id"]])
        );
        let main_listing = output(
            super::ListAgentChannelsTool(handles.clone(), scope.clone())
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        assert_eq!(main_listing["channels"][0]["active_member_count"], 3);
        assert_eq!(
            main_listing["channels"][0]["notification_subscriptions"]
                .as_array()
                .unwrap()
                .len(),
            3
        );

        context.agent_worker_name = Some("notify-manager".into());
        let manager_setter = super::SetAgentChannelSubscriptionsTool(
            handles.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        manager_setter.execute(&call("SetAgentChannelSubscriptions",serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","channel_posts":false,"thread_roots":[]}))).unwrap();
        setter.execute(&call("SetAgentChannelSubscriptions",serde_json::json!({"channel_id":topic,"agent_id":"notify-manager","channel_posts":false,"thread_roots":[]}))).unwrap();
        let empty = post("stored without notifications", None);
        assert_eq!(empty["queued_count"], 0);
        assert_eq!(empty["retained_archive_copy"], true);
        let read = output(
            super::ReadAgentChannelTool(handles.clone(), scope.clone())
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"post_id":empty["post_id"]}),
                ))
                .unwrap(),
        );
        assert_eq!(
            read["messages"][0]["message"],
            "stored without notifications"
        );
        assert_eq!(read["messages"][0]["recipient_count"], 0);
        assert!(
            read["messages"][0].get("delivery_mode").is_none(),
            "ordinary zero-notification post is not a silent append"
        );
        let before = std::fs::read(handles.supervisor.journal_path()).unwrap();
        assert_eq!(output(setter.execute(&setup).unwrap()), accepted);
        assert_eq!(
            std::fs::read(handles.supervisor.journal_path()).unwrap(),
            before
        );
        let changed = ToolUse::new(
            setup.id.clone(),
            "SetAgentChannelSubscriptions",
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","mode":"legacy"})
                .to_string(),
        )
        .unwrap();
        assert!(
            setter
                .execute(&changed)
                .unwrap_err()
                .to_string()
                .contains("different input")
        );
        assert_eq!(
            post("no replay resurrection", Some(&first["post_id"]))["queued_count"],
            0
        );

        setter
            .execute(&call(
                "SetAgentChannelSubscriptions",
                serde_json::json!({"channel_id":topic,"agent_id":"notify-peer","mode":"legacy"}),
            ))
            .unwrap();
        assert_eq!(
            post("legacy restored", Some(&first["post_id"]))["recipients"][0]["agent_id"],
            "notify-peer"
        );
        for input in [
            serde_json::json!({"channel_id":topic,"channel_posts":false,"thread_roots":[]}),
            serde_json::json!({"channel_id":topic,"agent_id":null,"mode":"legacy"}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","mode":null}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","channel_posts":null,"thread_roots":[]}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","channel_posts":true}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","channel_posts":false,"thread_roots":[reply["post_id"]]}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","channel_posts":false,"thread_roots":[first["post_id"],first["post_id"]]}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","channel_posts":false,"thread_roots":["a".repeat(64)]}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","channel_posts":false,"thread_roots":[0]}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","mode":"legacy","thread_roots":[]}),
            serde_json::json!({"channel_id":topic,"agent_id":"notify-worker","mode":"legacy","unknown":true}),
        ] {
            assert!(
                setter
                    .execute(&call("SetAgentChannelSubscriptions", input))
                    .is_err()
            );
        }
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let current = output(
            super::ListAgentChannelsTool(restored.clone(), scope.clone())
                .execute(&call("ListAgentChannels", serde_json::json!({})))
                .unwrap(),
        );
        assert_eq!(current["channels"][0]["active_member_count"], 3);
        assert_eq!(
            current["channels"][0]["notification_subscriptions"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(
            restored
                .supervisor
                .snapshot()
                .unwrap()
                .runs
                .iter()
                .all(|run| run
                    .spec
                    .subscriptions
                    .iter()
                    .any(|subscription| subscription == topic))
        );
        poem_session::root_registry::advance_generation(&handles.owner_session_id).unwrap();
        assert!(setter.execute(&setup).is_err());
    }

    #[test]
    fn channel_thread_activity_pages_freeze_posts_across_writes_and_restart() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("thread-activity-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        for name in ["activity-member", "activity-outsider"] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let output = |execution: poem_tools::ToolExecution| {
            serde_json::from_str::<serde_json::Value>(&execution.result.content).unwrap()
        };
        let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let created = output(
            super::CreateAgentChannelTool(handles.clone(), scope.clone())
                .execute(&call(
                    "CreateAgentChannel",
                    serde_json::json!({"name":"activity","agent_ids":["activity-member"]}),
                ))
                .unwrap(),
        );
        let topic = created["channel_id"].as_str().unwrap();
        let post = |message: &str, reply: Option<&serde_json::Value>, notify: bool| {
            let mut input =
                serde_json::json!({"channel_id":topic,"message":message,"notify":notify});
            if let Some(reply) = reply {
                input["reply_to"] = reply.clone();
            }
            output(
                super::PostAgentChannelTool(handles.clone(), scope.clone())
                    .execute(&call("PostAgentChannel", input))
                    .unwrap(),
            )
        };
        let first = post("first root", None, true);
        let second = post("second root", None, true);
        let third = post("third root", None, false);
        let reply = post("MATCH intermediate", Some(&first["post_id"]), true);
        let nested = post("旧🦀证据", Some(&reply["post_id"]), false);
        let read = |reader: &super::ReadAgentChannelTool, input: serde_json::Value| {
            output(reader.execute(&call("ReadAgentChannel", input)).unwrap())
        };
        let reader = super::ReadAgentChannelTool(handles.clone(), scope.clone());
        let page = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity","direction":"newest_first","limit":1}),
        );
        assert_eq!(page["total_threads"], 3);
        assert_eq!(page["threads"][0]["thread_root"], first["post_id"]);
        assert_eq!(page["threads"][0]["reply_count"], 2);
        assert_eq!(
            page["threads"][0]["latest_post"]["post_id"],
            nested["post_id"]
        );
        assert_eq!(page["snapshot_post_id"], nested["post_id"]);
        let old_search = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity","query":"match"}),
        );
        assert_eq!(
            old_search["threads"][0]["latest_post"]["post_id"], nested["post_id"],
            "activity is the latest readable post, not the latest query match"
        );

        // A reply moves an unseen root ahead of the first page; a new root would
        // also shift offset pages. Both stay outside the frozen continuation.
        let new_reply = post("MATCH new activity", Some(&second["post_id"]), true);
        let fourth = post("fourth root", None, false);
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let reader = super::ReadAgentChannelTool(restored.clone(), scope.clone());
        let before = restored.supervisor.snapshot().unwrap();
        let journal = std::fs::read(root.path().join("tasks/agent-supervisor.jsonl")).unwrap();
        let frozen = serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity","direction":"newest_first","snapshot_post_id":page["snapshot_post_id"],"after_post_id":page["next_after_post_id"],"limit":1});
        let next = read(&reader, frozen.clone());
        assert_eq!(next["total_threads"], 3);
        assert_eq!(next["threads"][0]["thread_root"], third["post_id"]);
        assert_eq!(next["snapshot_post_id"], page["snapshot_post_id"]);
        let mut final_input = frozen.clone();
        final_input["after_post_id"] = next["next_after_post_id"].clone();
        let final_page = read(&reader, final_input);
        assert_eq!(final_page["threads"][0]["thread_root"], second["post_id"]);
        assert_eq!(final_page["threads"][0]["reply_count"], 0);
        assert_eq!(
            final_page["threads"][0]["latest_post"]["post_id"],
            second["post_id"]
        );
        assert!(final_page["next_after_post_id"].is_null());
        let offset_page = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity","direction":"newest_first","snapshot_post_id":page["snapshot_post_id"],"cursor":1,"limit":1}),
        );
        assert_eq!(offset_page["threads"], next["threads"]);
        let fresh = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity","direction":"newest_first"}),
        );
        assert_eq!(fresh["total_threads"], 4);
        assert_eq!(fresh["threads"][0]["thread_root"], fourth["post_id"]);
        assert_eq!(fresh["threads"][1]["thread_root"], second["post_id"]);
        assert_eq!(
            fresh["threads"][1]["latest_post"]["post_id"],
            new_reply["post_id"]
        );
        assert_eq!(fresh["threads"][2]["thread_root"], first["post_id"]);
        let ascending = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity"}),
        );
        assert_eq!(ascending["threads"][0]["thread_root"], third["post_id"]);
        let created = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads","direction":"newest_first"}),
        );
        assert_eq!(created["threads"][0]["thread_root"], fourth["post_id"]);
        assert_eq!(created["threads"][1]["thread_root"], third["post_id"]);
        let default = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads"}),
        );
        let explicit = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"created","direction":"oldest_first"}),
        );
        assert_eq!(default, explicit);
        assert_eq!(default["threads"][0]["thread_root"], first["post_id"]);
        let searched = read(
            &reader,
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity","query":"MATCH","snapshot_post_id":page["snapshot_post_id"]}),
        );
        assert_eq!(
            searched["total_threads"], 1,
            "post-boundary search cannot include later replies"
        );
        assert_eq!(searched["threads"][0]["matching_post_count"], 1);
        assert_eq!(restored.supervisor.snapshot().unwrap(), before);
        assert_eq!(
            std::fs::read(root.path().join("tasks/agent-supervisor.jsonl")).unwrap(),
            journal
        );

        let other = output(
            super::CreateAgentChannelTool(handles.clone(), scope.clone())
                .execute(&call(
                    "CreateAgentChannel",
                    serde_json::json!({"name":"other"}),
                ))
                .unwrap(),
        );
        let empty = read(
            &reader,
            serde_json::json!({"channel_id":other["channel_id"],"view":"threads","sort":"activity","direction":"newest_first"}),
        );
        assert_eq!(empty["total_threads"], 0);
        assert!(empty["snapshot_post_id"].is_null());
        let other_post = output(super::PostAgentChannelTool(handles.clone(),scope.clone()).execute(&call("PostAgentChannel",serde_json::json!({"channel_id":other["channel_id"],"message":"other channel","notify":false}))).unwrap());
        for input in [
            serde_json::json!({"channel_id":topic,"sort":"activity"}),
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"unknown"}),
            serde_json::json!({"channel_id":topic,"view":"threads","sort":null}),
            serde_json::json!({"channel_id":topic,"view":"threads","direction":"descending"}),
            serde_json::json!({"channel_id":topic,"view":"threads","direction":null}),
            serde_json::json!({"channel_id":topic,"view":"threads","snapshot_post_id":null}),
            serde_json::json!({"channel_id":topic,"view":"threads","snapshot_post_id":"bad"}),
            serde_json::json!({"channel_id":topic,"view":"threads","snapshot_post_id":"a".repeat(64)}),
            serde_json::json!({"channel_id":topic,"view":"threads","snapshot_post_id":other_post["post_id"]}),
            serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity","cursor":1}),
            serde_json::json!({"channel_id":topic,"view":"threads","direction":"newest_first","after_post_id":first["post_id"]}),
            serde_json::json!({"channel_id":topic,"view":"threads","snapshot_post_id":first["post_id"],"after_post_id":second["post_id"]}),
        ] {
            assert!(reader.execute(&call("ReadAgentChannel", input)).is_err());
        }
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some("activity-outsider".into());
        let outsider = super::ReadAgentChannelTool(
            restored.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        assert!(
            outsider
                .execute(&call("ReadAgentChannel", frozen.clone()))
                .is_err(),
            "snapshot cannot confer channel access"
        );
        context.agent_worker_name = Some("activity-member".into());
        let member = super::ReadAgentChannelTool(
            restored.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        assert_eq!(read(&member, frozen.clone())["threads"], next["threads"]);
        // Reads were pure; only the explicit other-channel test setup mutated state.
        let before_other = before.channel_archive_posts.len();
        assert_eq!(
            restored
                .supervisor
                .snapshot()
                .unwrap()
                .channel_archive_posts
                .len(),
            before_other + 1
        );
        assert!(
            std::fs::read(root.path().join("tasks/agent-supervisor.jsonl"))
                .unwrap()
                .starts_with(&journal)
        );
        let read_journal = std::fs::read(root.path().join("tasks/agent-supervisor.jsonl")).unwrap();
        assert_eq!(read(&reader, frozen)["threads"], next["threads"]);
        assert_eq!(
            std::fs::read(root.path().join("tasks/agent-supervisor.jsonl")).unwrap(),
            read_journal
        );
        let control = poem_tools::ToolExecutionControl::new();
        control.cancel();
        assert!(matches!(
            reader.execute_with_control(
                &call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity"})
                ),
                &control
            ),
            Err(poem_tools::ToolError::Cancelled)
        ));
        poem_session::root_registry::advance_generation(&handles.owner_session_id).unwrap();
        assert!(reader.execute(&call("ReadAgentChannel",serde_json::json!({"channel_id":topic,"view":"threads","sort":"activity","snapshot_post_id":page["snapshot_post_id"]}))).is_err());
    }

    #[test]
    fn channel_thread_directory_groups_nested_reports_without_delivery_side_effects() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("thread-directory-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        for name in ["thread-author", "thread-reader", "thread-outsider"] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let created = super::CreateAgentChannelTool(handles.clone(),scope.clone())
            .execute(&call("CreateAgentChannel",serde_json::json!({"name":"discussions","agent_ids":["thread-author","thread-reader"]}))).unwrap();
        let created: serde_json::Value = serde_json::from_str(&created.result.content).unwrap();
        let topic = created["channel_id"].as_str().unwrap();
        let post = |input: serde_json::Value| {
            let result = super::PostAgentChannelTool(handles.clone(), scope.clone())
                .execute(&call("PostAgentChannel", input))
                .unwrap();
            serde_json::from_str::<serde_json::Value>(&result.result.content).unwrap()
        };
        let first =
            post(serde_json::json!({"channel_id":topic,"message":"报告🦀e\u{301}".repeat(100)}));
        let second =
            post(serde_json::json!({"channel_id":topic,"message":"second independent discussion"}));
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let reader = super::ReadAgentChannelTool(restored.clone(), scope.clone());
        let read = |input: serde_json::Value| {
            let result = reader.execute(&call("ReadAgentChannel", input)).unwrap();
            serde_json::from_str::<serde_json::Value>(&result.result.content).unwrap()
        };
        let page = read(serde_json::json!({"channel_id":topic,"view":"threads","limit":1}));
        assert_eq!(page["total_threads"], 2);
        assert_eq!(page["remaining"], 1);
        assert_eq!(page["threads"][0]["thread_root"], first["post_id"]);
        assert_eq!(page["next_after_post_id"], first["post_id"]);
        assert_eq!(
            page["threads"][0]["root_post"]["message"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            240
        );
        assert_eq!(page["threads"][0]["root_post"]["n_chars"], 500);
        assert_eq!(page["threads"][0]["root_post"]["content_truncated"], true);
        assert_eq!(
            page["threads"][0]["post_count"], 1,
            "recipient copies do not create discussions"
        );
        let reply = post(
            serde_json::json!({"channel_id":topic,"message":"intermediate reply","reply_to":first["post_id"]}),
        );
        let mut child_context = crate::CliContext::snapshot();
        child_context.agent_worker_name = Some("thread-author".into());
        let child_scope = super::AgentToolScope::for_context(&child_context).unwrap();
        let nested = super::PostAgentChannelTool(handles.clone(),child_scope.clone()).execute(&call("PostAgentChannel",
            serde_json::json!({"channel_id":topic,"message":"最新🦀 MATCH evidence","reply_to":reply["post_id"]}))).unwrap();
        let nested: serde_json::Value = serde_json::from_str(&nested.result.content).unwrap();
        let third = post(serde_json::json!({"channel_id":topic,"message":"third discussion"}));
        let before = restored.supervisor.snapshot().unwrap();
        let journal = std::fs::read(root.path().join("tasks/agent-supervisor.jsonl")).unwrap();
        let next = read(
            serde_json::json!({"channel_id":topic,"view":"threads","after_post_id":page["next_after_post_id"]}),
        );
        assert_eq!(next["threads"].as_array().unwrap().len(), 2);
        assert_eq!(next["threads"][0]["thread_root"], second["post_id"]);
        assert_eq!(next["threads"][1]["thread_root"], third["post_id"]);
        assert!(next["next_after_post_id"].is_null());
        let searched = read(
            serde_json::json!({"channel_id":topic,"view":"threads","query":"match EVIDENCE","max_chars_per_post":3}),
        );
        assert_eq!(searched["total_threads"], 1);
        let discussion = &searched["threads"][0];
        assert_eq!(discussion["thread_root"], first["post_id"]);
        assert_eq!(discussion["post_count"], 3);
        assert_eq!(discussion["reply_count"], 2);
        assert_eq!(discussion["matching_post_count"], 1);
        assert_eq!(discussion["root_post"]["message"], "报告🦀");
        assert_eq!(discussion["latest_post"]["message"], "最新🦀");
        assert_eq!(discussion["latest_post"]["post_id"], nested["post_id"]);
        assert_eq!(discussion["latest_post"]["sender"], "thread-author");
        assert_eq!(discussion["latest_post"]["recipient_count"], 1);
        assert_eq!(discussion["incomplete_root"], false);
        let thread =
            read(serde_json::json!({"channel_id":topic,"thread_root":discussion["thread_root"]}));
        assert_eq!(
            thread["total_posts"], 3,
            "directory roots are directly readable"
        );
        let full = read(
            serde_json::json!({"channel_id":topic,"post_id":discussion["latest_post"]["post_id"]}),
        );
        assert_eq!(full["messages"][0]["message"], "最新🦀 MATCH evidence");
        let legacy = read(serde_json::json!({"channel_id":topic}));
        let explicit = read(serde_json::json!({"channel_id":topic,"view":"posts"}));
        assert_eq!(
            legacy, explicit,
            "default legacy shape and behavior stay identical"
        );
        assert_eq!(legacy["total_posts"], 5);
        assert_eq!(
            read(serde_json::json!({"channel_id":topic,"view":"threads","cursor":1,"limit":1}))["threads"]
                [0]["thread_root"],
            second["post_id"]
        );
        for input in [
            serde_json::json!({"channel_id":topic,"view":"unknown"}),
            serde_json::json!({"channel_id":topic,"view":null}),
            serde_json::json!({"channel_id":topic,"view":"threads","thread_root":first["post_id"]}),
            serde_json::json!({"channel_id":topic,"view":"threads","post_id":first["post_id"]}),
            serde_json::json!({"channel_id":topic,"view":"threads","offset_chars":0}),
            serde_json::json!({"channel_id":topic,"view":"threads","limit_chars":1}),
            serde_json::json!({"channel_id":topic,"view":"threads","after_post_id":reply["post_id"]}),
            serde_json::json!({"channel_id":topic,"view":"threads","query":"absent","after_post_id":first["post_id"]}),
            serde_json::json!({"channel_id":topic,"view":"threads","cursor":4}),
        ] {
            assert!(reader.execute(&call("ReadAgentChannel", input)).is_err());
        }
        child_context.agent_worker_name = Some("thread-outsider".into());
        assert!(
            super::ReadAgentChannelTool(
                restored.clone(),
                super::AgentToolScope::for_context(&child_context).unwrap()
            )
            .execute(&call(
                "ReadAgentChannel",
                serde_json::json!({"channel_id":topic,"view":"threads"})
            ))
            .is_err()
        );
        let empty = read(
            serde_json::json!({"channel_id":topic,"view":"threads","query":"absent","timeout_ms":5}),
        );
        assert_eq!(empty["timed_out"], true);
        assert_eq!(empty["total_threads"], 0);
        let ready = read(serde_json::json!({"channel_id":topic,"view":"threads","timeout_ms":100}));
        assert_eq!(ready["timed_out"], false);
        assert_eq!(restored.supervisor.snapshot().unwrap(), before);
        assert_eq!(
            std::fs::read(root.path().join("tasks/agent-supervisor.jsonl")).unwrap(),
            journal,
            "directory reads never change leases, receipts or journal bytes"
        );
        super::UnsubscribeAgentChannelTool(handles.clone(), scope.clone())
            .execute(&call(
                "UnsubscribeAgentChannel",
                serde_json::json!({"channel_id":topic,"agent_id":"thread-author"}),
            ))
            .unwrap();
        let former = super::ReadAgentChannelTool(restored.clone(), child_scope)
            .execute(&call(
                "ReadAgentChannel",
                serde_json::json!({"channel_id":topic,"view":"threads"}),
            ))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&former.result.content).unwrap()["total_threads"],
            3
        );
        let control = poem_tools::ToolExecutionControl::new();
        control.cancel();
        assert!(matches!(
            reader.execute_with_control(
                &call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"view":"threads"})
                ),
                &control
            ),
            Err(poem_tools::ToolError::Cancelled)
        ));
        poem_session::root_registry::advance_generation(&handles.owner_session_id).unwrap();
        assert!(
            reader
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"view":"threads"})
                ))
                .is_err()
        );
    }

    #[test]
    fn channel_report_previews_and_unicode_segments_preserve_acl_and_receipts() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("channel-report-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        for name in ["report-recipient", "report-stranger"] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let created = super::CreateAgentChannelTool(handles.clone(), scope.clone())
            .execute(&call(
                "CreateAgentChannel",
                serde_json::json!({"name":"reports","agent_ids":["report-recipient"]}),
            ))
            .unwrap();
        let created: serde_json::Value = serde_json::from_str(&created.result.content).unwrap();
        let topic = created["channel_id"].as_str().unwrap();
        // Includes multibyte characters, a combining scalar, quotes and newline.
        let body = "报告🦀e\u{301}\n\"安全\"完成".repeat(600);
        assert!(body.len() < 32_768);
        let posted = super::PostAgentChannelTool(handles.clone(), scope.clone())
            .execute(&call(
                "PostAgentChannel",
                serde_json::json!({"channel_id":topic,"message":body}),
            ))
            .unwrap();
        let posted: serde_json::Value = serde_json::from_str(&posted.result.content).unwrap();
        let post_id = posted["post_id"].as_str().unwrap();
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let reader = super::ReadAgentChannelTool(restored.clone(), scope.clone());
        let read = |input: serde_json::Value| {
            let result = reader.execute(&call("ReadAgentChannel", input)).unwrap();
            serde_json::from_str::<serde_json::Value>(&result.result.content).unwrap()
        };
        let full = read(serde_json::json!({"channel_id":topic}));
        assert_eq!(
            full["messages"][0]["message"], body,
            "legacy reads preserve full content"
        );
        assert!(full["messages"][0].get("n_chars").is_none());
        let preview = read(serde_json::json!({"channel_id":topic,"max_chars_per_post":3}));
        assert_eq!(preview["messages"][0]["message"], "报告🦀");
        assert_eq!(preview["messages"][0]["n_chars"], body.chars().count());
        assert_eq!(preview["messages"][0]["next_offset_chars"], 3);
        assert_eq!(preview["messages"][0]["has_more_chars"], true);
        assert_eq!(preview["messages"][0]["content_truncated"], true);
        assert_eq!(
            preview["messages"][0]["post_sequence"],
            full["messages"][0]["post_sequence"]
        );
        let default_part = read(serde_json::json!({"channel_id":topic,"post_id":post_id}));
        assert_eq!(
            default_part["messages"][0]["message"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            4_000
        );
        let mut assembled = String::new();
        let mut offset = 0;
        loop {
            let page = read(
                serde_json::json!({"channel_id":topic,"post_id":post_id,"offset_chars":offset,"limit_chars":997}),
            );
            let segment = &page["messages"][0];
            assert_eq!(page["messages"].as_array().unwrap().len(), 1);
            assert_eq!(segment["offset_chars"], offset);
            assembled.push_str(segment["message"].as_str().unwrap());
            let next = segment["next_offset_chars"].as_u64().unwrap();
            assert!(next > offset);
            offset = next;
            if segment["has_more_chars"] == false {
                break;
            }
        }
        assert_eq!(
            assembled, body,
            "segments must reassemble every original Unicode scalar"
        );
        let empty =
            read(serde_json::json!({"channel_id":topic,"post_id":post_id,"offset_chars":offset}));
        assert_eq!(empty["messages"][0]["message"], "");
        assert_eq!(empty["messages"][0]["has_more_chars"], false);
        for input in [
            serde_json::json!({"channel_id":topic,"post_id":post_id,"offset_chars":offset+1}),
            serde_json::json!({"channel_id":topic,"post_id":"f".repeat(64)}),
            serde_json::json!({"channel_id":topic,"post_id":"bad"}),
            serde_json::json!({"channel_id":topic,"offset_chars":0}),
            serde_json::json!({"channel_id":topic,"limit_chars":1}),
            serde_json::json!({"channel_id":topic,"max_chars_per_post":0}),
            serde_json::json!({"channel_id":topic,"max_chars_per_post":4001}),
            serde_json::json!({"channel_id":topic,"max_chars_per_post":"3"}),
            serde_json::json!({"channel_id":topic,"post_id":post_id,"limit_chars":16001}),
            serde_json::json!({"channel_id":topic,"post_id":post_id,"offset_chars":-1}),
        ] {
            assert!(reader.execute(&call("ReadAgentChannel", input)).is_err());
        }
        for (key, value) in [
            ("query", serde_json::json!("")),
            ("thread_root", serde_json::json!(post_id)),
            ("cursor", serde_json::json!(0)),
            ("after_post_id", serde_json::json!(post_id)),
            ("limit", serde_json::json!(1)),
            ("max_chars_per_post", serde_json::json!(3)),
        ] {
            let mut input = serde_json::json!({"channel_id":topic,"post_id":post_id});
            input[key] = value;
            assert!(
                reader.execute(&call("ReadAgentChannel", input)).is_err(),
                "reject mixed {key}"
            );
        }
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some("report-stranger".into());
        let stranger = super::ReadAgentChannelTool(
            restored.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        assert!(
            stranger
                .execute(&call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"post_id":post_id})
                ))
                .is_err()
        );
        context.agent_worker_name = Some("report-recipient".into());
        let member = super::ReadAgentChannelTool(
            restored.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        let member_part = member
            .execute(&call(
                "ReadAgentChannel",
                serde_json::json!({"channel_id":topic,"post_id":post_id,"limit_chars":3}),
            ))
            .unwrap();
        assert!(member_part.result.content.contains("报告🦀"));
        let receipt = restored
            .control_plane
            .pending_message_status(
                &AgentId::new("report-recipient").unwrap(),
                posted["recipients"][0]["message_id"].as_str().unwrap(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(receipt.delivery_attempts, 0);
        assert!(receipt.acked_at_ms.is_none());
        let control = poem_tools::ToolExecutionControl::new();
        control.cancel();
        assert!(matches!(
            reader.execute_with_control(
                &call(
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":topic,"post_id":post_id})
                ),
                &control
            ),
            Err(poem_tools::ToolError::Cancelled)
        ));
    }

    #[test]
    fn channel_reply_retains_its_root_after_original_recipients_unsubscribe() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("channel-handoff-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let ids = [
            "old-reviewer",
            "new-reviewer",
            "new-peer",
            "uninvited-reviewer",
        ];
        for name in ids {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let main_scope =
            super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let call = |name: &str, input: serde_json::Value| {
            ToolUse::new(ToolUseId::generated(), name, input.to_string()).unwrap()
        };
        let create = super::CreateAgentChannelTool(handles.clone(), main_scope.clone());
        let created = create
            .execute(&call(
                "CreateAgentChannel",
                serde_json::json!({
                    "name":"handoff", "agent_ids":[ids[0]]
                }),
            ))
            .unwrap();
        let created: serde_json::Value = serde_json::from_str(&created.result.content).unwrap();
        let topic = created["channel_id"].as_str().unwrap();
        let initial = super::PostAgentChannelTool(handles.clone(), main_scope.clone())
            .execute(&call(
                "PostAgentChannel",
                serde_json::json!({
                    "channel_id":topic, "message":"original review request"
                }),
            ))
            .unwrap();
        let initial: serde_json::Value = serde_json::from_str(&initial.result.content).unwrap();
        assert_eq!(initial["queued_count"], 1);
        let root_post = initial["post_id"].as_str().unwrap();
        let leave = super::UnsubscribeAgentChannelTool(handles.clone(), main_scope.clone());
        leave
            .execute(&call(
                "UnsubscribeAgentChannel",
                serde_json::json!({
                    "channel_id":topic, "agent_id":ids[0]
                }),
            ))
            .unwrap();
        let join = super::SubscribeAgentChannelTool(handles.clone(), main_scope.clone());
        for name in [ids[1], ids[2]] {
            join.execute(&call(
                "SubscribeAgentChannel",
                serde_json::json!({
                    "channel_id":topic, "agent_id":name
                }),
            ))
            .unwrap();
        }
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some(ids[1].into());
        let scope = super::AgentToolScope::for_context(&context).unwrap();
        let reader = super::ReadAgentChannelTool(restored.clone(), scope.clone());
        let read_call = call(
            "ReadAgentChannel",
            serde_json::json!({
                "channel_id":topic, "thread_root":root_post
            }),
        );
        let before = reader.execute(&read_call).unwrap();
        let before: serde_json::Value = serde_json::from_str(&before.result.content).unwrap();
        assert_eq!(
            before["total_posts"], 1,
            "invited members can already read the retained root"
        );

        let reply = super::PostAgentChannelTool(restored.clone(), scope.clone())
            .execute(&call(
                "PostAgentChannel",
                serde_json::json!({
                    "channel_id":topic, "message":"handoff review complete", "reply_to":root_post
                }),
            ))
            .unwrap();
        let reply: serde_json::Value = serde_json::from_str(&reply.result.content).unwrap();
        assert_eq!(reply["reply_to"], root_post);
        assert_eq!(reply["queued_count"], 1);
        assert_eq!(reply["recipients"][0]["agent_id"], ids[2]);
        let after = reader.execute(&read_call).unwrap();
        let after: serde_json::Value = serde_json::from_str(&after.result.content).unwrap();
        assert_eq!(after["total_posts"], 2);
        assert_eq!(after["messages"][0]["post_id"], root_post);
        assert_eq!(after["messages"][1]["reply_to"], root_post);
        let old = restored
            .supervisor
            .snapshot()
            .unwrap()
            .runs
            .into_iter()
            .find(|run| run.spec.id.as_str() == ids[0])
            .unwrap();
        assert_eq!(
            old.pending_message_history.len(),
            1,
            "leaving does not receive later replies"
        );
        assert_eq!(old.pending_message_history[0].delivery_attempts, 0);
        assert!(old.pending_message_history[0].acked_at_ms.is_none());

        let other = create
            .execute(&call(
                "CreateAgentChannel",
                serde_json::json!({
                    "name":"other", "agent_ids":[ids[1],ids[2]]
                }),
            ))
            .unwrap();
        let other: serde_json::Value = serde_json::from_str(&other.result.content).unwrap();
        let invalid = call(
            "PostAgentChannel",
            serde_json::json!({
                "channel_id":other["channel_id"], "message":"wrong channel", "reply_to":root_post
            }),
        );
        assert!(
            super::PostAgentChannelTool(restored.clone(), scope)
                .execute(&invalid)
                .is_err(),
            "a retained post from another channel must not become a reply root"
        );
        context.agent_worker_name = Some(ids[3].into());
        let stranger = super::PostAgentChannelTool(
            restored.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        assert!(
            stranger
                .execute(&call(
                    "PostAgentChannel",
                    serde_json::json!({
                        "channel_id":topic, "message":"uninvited reply", "reply_to":root_post
                    })
                ))
                .is_err(),
            "knowing a retained root does not grant channel publishing rights"
        );
        let final_page = reader.execute(&read_call).unwrap();
        let final_page: serde_json::Value =
            serde_json::from_str(&final_page.result.content).unwrap();
        assert_eq!(
            final_page["total_posts"], 2,
            "rejected replies must not persist partial posts"
        );
    }

    #[test]
    fn channel_keyset_continuation_keeps_reports_when_wall_clock_moves_backwards() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("channel-order-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        for name in ["order-owner", "order-child"] {
            handles
                .control_plane
                .launch(
                    format!("launch-{name}"),
                    None,
                    AgentSpec {
                        id: AgentId::new(name).unwrap(),
                        role: "reviewer".into(),
                        prompt: "private".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let scope = super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let create = super::CreateAgentChannelTool(handles.clone(), scope.clone());
        let created = create
            .execute(
                &ToolUse::new(
                    ToolUseId::generated(),
                    "CreateAgentChannel",
                    r#"{"name":"ordered-reports","agent_ids":["order-owner","order-child"]}"#,
                )
                .unwrap(),
            )
            .unwrap();
        let created: serde_json::Value = serde_json::from_str(&created.result.content).unwrap();
        let channel_id = created["channel_id"].as_str().unwrap();
        let poster = super::PostAgentChannelTool(handles.clone(), scope.clone());
        let post = |id: &str, body: &str| {
            let execution = poster
                .execute(
                    &ToolUse::new(
                        ToolUseId::new(id).unwrap(),
                        "PostAgentChannel",
                        serde_json::json!({"channel_id":channel_id,"message":body}).to_string(),
                    )
                    .unwrap(),
                )
                .unwrap();
            serde_json::from_str::<serde_json::Value>(&execution.result.content).unwrap()
        };
        let first = post("ordered-report-one", "first report");
        let first_id = first["post_id"].as_str().unwrap().to_string();
        let set_time = |event: &str, digest: &str, time: u64| {
            handles
                .supervisor
                .commit(event, "test_clock_adjustment", |orchestrator| {
                    for name in ["order-owner", "order-child"] {
                        let run = orchestrator
                            .get_run_mut(&AgentId::new(name).unwrap())
                            .unwrap();
                        for record in &mut run.pending_message_history {
                            if record
                                .message_id
                                .starts_with(&format!("agent-channel:{digest}:"))
                            {
                                record.queued_at_ms = time;
                            }
                        }
                    }
                    Ok(())
                })
                .unwrap();
        };
        set_time("first-report-clock", &first_id, 9_000);
        let reader = super::ReadAgentChannelTool(handles.clone(), scope.clone());
        let initial = reader
            .execute(
                &ToolUse::new(
                    ToolUseId::generated(),
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":channel_id,"limit":1}).to_string(),
                )
                .unwrap(),
            )
            .unwrap();
        let initial: serde_json::Value = serde_json::from_str(&initial.result.content).unwrap();
        assert_eq!(initial["messages"][0]["post_id"], first_id);
        let second = post("ordered-report-two", "report after a backwards wall clock");
        let second_id = second["post_id"].as_str().unwrap();
        set_time("second-report-clock", second_id, 1);

        // Reopen to ensure ordering comes from durable history, not process-local state.
        let restored =
            super::SessionAgentHandles::new(&session, root.path().join("tasks")).unwrap();
        let reader = super::ReadAgentChannelTool(restored.clone(), scope);
        let next = reader
            .execute(
                &ToolUse::new(
                    ToolUseId::generated(),
                    "ReadAgentChannel",
                    serde_json::json!({"channel_id":channel_id,"after_post_id":first_id,"limit":1})
                        .to_string(),
                )
                .unwrap(),
            )
            .unwrap();
        let next: serde_json::Value = serde_json::from_str(&next.result.content).unwrap();
        assert_eq!(
            next["messages"].as_array().unwrap().len(),
            1,
            "a later committed report must remain after its already-read anchor despite clock rollback"
        );
        assert_eq!(next["messages"][0]["post_id"], second_id);
        let first_sequence = initial["messages"][0]["post_sequence"].as_u64().unwrap();
        let next_sequence = next["messages"][0]["post_sequence"].as_u64().unwrap();
        assert!(next_sequence > first_sequence);
        for recipient in second["recipients"].as_array().unwrap() {
            let receipt = restored
                .control_plane
                .pending_message_status(
                    &AgentId::new(recipient["agent_id"].as_str().unwrap()).unwrap(),
                    recipient["message_id"].as_str().unwrap(),
                )
                .unwrap()
                .unwrap();
            assert_eq!(receipt.delivery_attempts, 0);
            assert!(receipt.acked_at_ms.is_none());
        }
    }

    #[test]
    fn channel_wait_observes_independent_writer_without_consuming_and_supports_cancel() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionId::new(format!("channel-wait-{}", uuid::Uuid::new_v4())).unwrap();
        let task_root = root.path().join("tasks");
        let handles = super::SessionAgentHandles::new(&session, task_root.clone()).unwrap();
        let spec = |name: &str| AgentSpec {
            id: AgentId::new(name).unwrap(),
            role: "reviewer".into(),
            prompt: "private".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        let owner = AgentId::new("wait-owner").unwrap();
        let child = AgentId::new("wait-child").unwrap();
        handles
            .control_plane
            .launch("wait-owner-launch", None, spec(owner.as_str()))
            .unwrap();
        handles
            .control_plane
            .launch("wait-child-launch", Some(&owner), spec(child.as_str()))
            .unwrap();
        handles
            .control_plane
            .launch("wait-stranger-launch", None, spec("wait-stranger"))
            .unwrap();
        let main_scope =
            super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let create = super::CreateAgentChannelTool(handles.clone(), main_scope.clone());
        let created = create
            .execute(
                &ToolUse::new(
                    ToolUseId::generated(),
                    "CreateAgentChannel",
                    serde_json::json!({"name":"reports","agent_ids":[owner.as_str(),child.as_str()]})
                        .to_string(),
                )
                .unwrap(),
            )
            .unwrap();
        let created: serde_json::Value = serde_json::from_str(&created.result.content).unwrap();
        let channel_id = created["channel_id"].as_str().unwrap().to_string();
        let mailbox = handles.control_plane.subscribe_mailbox(&owner);

        let make_call = |anchor: Option<&str>, timeout_ms: u64| {
            let mut input = serde_json::json!({"channel_id":channel_id,"timeout_ms":timeout_ms});
            if let Some(anchor) = anchor {
                input["after_post_id"] = serde_json::json!(anchor);
            }
            ToolUse::new(
                ToolUseId::generated(),
                "ReadAgentChannel",
                input.to_string(),
            )
            .unwrap()
        };
        let waiting_call = make_call(None, 2_000);
        let reader_handles = handles.clone();
        let reader_scope = main_scope.clone();
        let waiting = std::thread::spawn(move || {
            super::ReadAgentChannelTool(reader_handles, reader_scope).execute(&waiting_call)
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !waiting.is_finished(),
            "empty channel must wait for a report"
        );

        // The writer has a separate supervisor/cache, as another process would.
        let writer_handles = super::SessionAgentHandles::new(&session, task_root).unwrap();
        let mut child_context = crate::CliContext::snapshot();
        child_context.agent_worker_name = Some(child.as_str().into());
        let writer = super::PostAgentChannelTool(
            writer_handles,
            super::AgentToolScope::for_context(&child_context).unwrap(),
        );
        let sent = writer
            .execute(
                &ToolUse::new(
                    ToolUseId::generated(),
                    "PostAgentChannel",
                    serde_json::json!({"channel_id":channel_id,"message":"child progress report"})
                        .to_string(),
                )
                .unwrap(),
            )
            .unwrap();
        let sent: serde_json::Value = serde_json::from_str(&sent.result.content).unwrap();
        let received = waiting.join().unwrap().unwrap();
        let received: serde_json::Value = serde_json::from_str(&received.result.content).unwrap();
        assert_eq!(received["timed_out"], false);
        assert_eq!(received["messages"][0]["post_id"], sent["post_id"]);
        assert_eq!(received["messages"][0]["sender"], child.as_str());
        assert_eq!(received["messages"][0]["message"], "child progress report");
        assert!(
            mailbox.is_current(),
            "reader must not replace the worker wake slot"
        );
        let receipt = handles
            .control_plane
            .pending_message_status(
                &owner,
                sent["recipients"][0]["message_id"].as_str().unwrap(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(receipt.delivery_attempts, 0);
        assert!(
            receipt.acked_at_ms.is_none(),
            "observing must not consume or acknowledge"
        );
        let post_id = sent["post_id"].as_str().unwrap();
        let reader = super::ReadAgentChannelTool(handles.clone(), main_scope.clone());
        let timed_out = reader.execute(&make_call(Some(post_id), 20)).unwrap();
        let timed_out: serde_json::Value = serde_json::from_str(&timed_out.result.content).unwrap();
        assert_eq!(timed_out["timed_out"], true);
        assert!(timed_out["messages"].as_array().unwrap().is_empty());
        let immediate = reader.execute(&make_call(Some(post_id), 0)).unwrap();
        let immediate: serde_json::Value = serde_json::from_str(&immediate.result.content).unwrap();
        assert!(
            immediate.get("timed_out").is_none(),
            "legacy zero-wait output is unchanged"
        );

        let control = poem_tools::ToolExecutionControl::new();
        let cancel = control.clone();
        let cancel_call = make_call(Some(post_id), 30_000);
        let cancel_handles = handles.clone();
        let cancel_scope = main_scope.clone();
        let cancelled = std::thread::spawn(move || {
            super::ReadAgentChannelTool(cancel_handles, cancel_scope)
                .execute_with_control(&cancel_call, &control)
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        cancel.cancel();
        assert!(matches!(
            cancelled.join().unwrap(),
            Err(poem_tools::ToolError::Cancelled)
        ));
        let timed_control = poem_tools::ToolExecutionControl::new();
        timed_control.timeout();
        assert!(matches!(
            reader.execute_with_control(&make_call(Some(post_id), 30_000), &timed_control),
            Err(poem_tools::ToolError::TimedOut { .. })
        ));

        let mut stranger = crate::CliContext::snapshot();
        stranger.agent_worker_name = Some("wait-stranger".into());
        let denied = super::ReadAgentChannelTool(
            handles.clone(),
            super::AgentToolScope::for_context(&stranger).unwrap(),
        );
        assert!(
            denied.execute(&make_call(None, 30_000)).is_err(),
            "waiting must enforce channel ACL before returning data"
        );
        for timeout_ms in [
            serde_json::json!(-1),
            serde_json::json!(30_001),
            serde_json::json!("100"),
            serde_json::Value::Null,
        ] {
            let invalid = ToolUse::new(
                ToolUseId::generated(),
                "ReadAgentChannel",
                serde_json::json!({"channel_id":channel_id,"timeout_ms":timeout_ms}).to_string(),
            )
            .unwrap();
            assert!(reader.execute(&invalid).is_err());
        }
    }

    #[test]
    fn durable_agent_channel_supports_scoped_membership_posts_and_history() {
        let root =
            std::env::temp_dir().join(format!("poem-agent-channel-{}", uuid::Uuid::new_v4()));
        let session =
            SessionId::new(format!("agent-channel-session-{}", uuid::Uuid::new_v4())).unwrap();
        let handles = super::SessionAgentHandles::new(&session, root.join("tasks")).unwrap();
        let root_id = AgentId::new("channel-owner-root").unwrap();
        let owner_id = AgentId::new("channel-owner").unwrap();
        let child_id = AgentId::new("channel-member").unwrap();
        let sibling_id = AgentId::new("channel-sibling").unwrap();
        let make_spec = |id: &AgentId| AgentSpec {
            id: id.clone(),
            role: "test".into(),
            prompt: "private".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        handles
            .control_plane
            .launch("channel-root-launch", None, make_spec(&root_id))
            .unwrap();
        handles
            .control_plane
            .launch("channel-owner-launch", Some(&root_id), make_spec(&owner_id))
            .unwrap();
        handles
            .control_plane
            .launch(
                "channel-child-launch",
                Some(&owner_id),
                make_spec(&child_id),
            )
            .unwrap();
        handles
            .control_plane
            .launch(
                "channel-sibling-launch",
                Some(&root_id),
                make_spec(&sibling_id),
            )
            .unwrap();
        let mut owner_context = crate::CliContext::snapshot();
        owner_context.agent_worker_name = Some(owner_id.as_str().to_string());
        let owner_scope = super::AgentToolScope::for_context(&owner_context).unwrap();
        let create = super::CreateAgentChannelTool(handles.clone(), owner_scope.clone());
        assert!(
            create.requires_permission(
                &ToolUse::new(
                    ToolUseId::new("channel-create-permission").unwrap(),
                    "CreateAgentChannel",
                    r#"{"name":"review"}"#
                )
                .unwrap()
            )
        );
        let create_call = ToolUse::new(
            ToolUseId::new("channel-create-call").unwrap(),
            "CreateAgentChannel",
            serde_json::json!({"name":"review","agent_ids":[child_id.as_str()]}).to_string(),
        )
        .unwrap();
        let created: serde_json::Value =
            serde_json::from_str(&create.execute(&create_call).unwrap().result.content).unwrap();
        let channel_id = created["channel_id"].as_str().unwrap().to_string();
        assert_eq!(created["member_count"], 2);
        let list = super::ListAgentChannelsTool(handles.clone(), owner_scope.clone());
        assert!(
            list.is_read_only(
                &ToolUse::new(
                    ToolUseId::new("channel-list-readonly").unwrap(),
                    "ListAgentChannels",
                    "{}"
                )
                .unwrap()
            )
        );
        let listed: serde_json::Value = serde_json::from_str(
            &list
                .execute(
                    &ToolUse::new(
                        ToolUseId::new("channel-list-call").unwrap(),
                        "ListAgentChannels",
                        "{}",
                    )
                    .unwrap(),
                )
                .unwrap()
                .result
                .content,
        )
        .unwrap();
        assert_eq!(listed["count"], 1);
        assert_eq!(listed["channels"][0]["channel_id"], channel_id);
        assert_eq!(listed["channels"][0]["member_count"], 2);
        assert!(!listed.to_string().contains(sibling_id.as_str()));

        let post = super::PostAgentChannelTool(handles.clone(), owner_scope.clone());
        let post_call = ToolUse::new(
            ToolUseId::new("owner-channel-post").unwrap(),
            "PostAgentChannel",
            serde_json::json!({"channel_id":channel_id,"message":"please review"}).to_string(),
        )
        .unwrap();
        let post_output: serde_json::Value =
            serde_json::from_str(&post.execute(&post_call).unwrap().result.content).unwrap();
        assert_eq!(post_output["queued_count"], 1);
        assert_eq!(post_output["post_id"].as_str().unwrap().len(), 64);
        assert_eq!(post_output["recipients"][0]["agent_id"], child_id.as_str());

        let mut child_context = owner_context.clone();
        child_context.agent_worker_name = Some(child_id.as_str().to_string());
        let child_scope = super::AgentToolScope::for_context(&child_context).unwrap();
        let child_post = super::PostAgentChannelTool(handles.clone(), child_scope.clone());
        let invalid_reply=ToolUse::new(ToolUseId::new("child-channel-invalid-reply").unwrap(),"PostAgentChannel",serde_json::json!({"channel_id":channel_id,"message":"orphan","reply_to":"ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"}).to_string()).unwrap();
        assert!(
            child_post.execute(&invalid_reply).is_err(),
            "reply roots must belong to the selected channel"
        );
        let reply_call=ToolUse::new(ToolUseId::new("child-channel-reply").unwrap(),"PostAgentChannel",serde_json::json!({"channel_id":channel_id,"message":"review complete","reply_to":post_output["post_id"]}).to_string()).unwrap();
        let reply: serde_json::Value =
            serde_json::from_str(&child_post.execute(&reply_call).unwrap().result.content).unwrap();
        assert_eq!(reply["queued_count"], 1);
        assert_eq!(reply["recipients"][0]["agent_id"], owner_id.as_str());
        assert_eq!(reply["reply_to"], post_output["post_id"]);
        let nested_call=ToolUse::new(ToolUseId::new("owner-channel-nested-reply").unwrap(),"PostAgentChannel",serde_json::json!({"channel_id":channel_id,"message":"thanks, closing the review","reply_to":reply["post_id"]}).to_string()).unwrap();
        let nested: serde_json::Value =
            serde_json::from_str(&post.execute(&nested_call).unwrap().result.content).unwrap();
        assert_eq!(nested["reply_to"], reply["post_id"]);
        assert_eq!(nested["recipients"][0]["agent_id"], child_id.as_str());
        let read = super::ReadAgentChannelTool(handles.clone(), child_scope.clone());
        assert!(
            read.is_read_only(
                &ToolUse::new(
                    ToolUseId::new("channel-read-readonly").unwrap(),
                    "ReadAgentChannel",
                    r#"{"channel_id":"channel-test"}"#
                )
                .unwrap()
            )
        );
        let page_call = ToolUse::new(
            ToolUseId::new("channel-read-page").unwrap(),
            "ReadAgentChannel",
            serde_json::json!({"channel_id":channel_id,"cursor":0,"limit":1}).to_string(),
        )
        .unwrap();
        let page: serde_json::Value =
            serde_json::from_str(&read.execute(&page_call).unwrap().result.content).unwrap();
        assert_eq!(page["total_posts"], 3);
        assert_eq!(page["messages"].as_array().unwrap().len(), 1);
        assert_eq!(page["next_cursor"], 1);
        assert_eq!(page["next_after_post_id"], page["messages"][0]["post_id"]);
        let next = ToolUse::new(
            ToolUseId::new("channel-read-next").unwrap(),
            "ReadAgentChannel",
            serde_json::json!({"channel_id":channel_id,"cursor":1,"limit":1}).to_string(),
        )
        .unwrap();
        let page2: serde_json::Value =
            serde_json::from_str(&read.execute(&next).unwrap().result.content).unwrap();
        assert_eq!(
            page2["messages"].as_array().unwrap()[0]["message"],
            "review complete"
        );
        let fourth_call = ToolUse::new(
            ToolUseId::new("owner-channel-after-page").unwrap(),
            "PostAgentChannel",
            serde_json::json!({"channel_id":channel_id,"message":"arrived after page one"})
                .to_string(),
        )
        .unwrap();
        let fourth: serde_json::Value =
            serde_json::from_str(&post.execute(&fourth_call).unwrap().result.content).unwrap();
        let keyset_next=ToolUse::new(ToolUseId::new("channel-read-keyset-next").unwrap(),"ReadAgentChannel",serde_json::json!({"channel_id":channel_id,"after_post_id":page["messages"][0]["post_id"],"limit":10}).to_string()).unwrap();
        let keyset_page: serde_json::Value =
            serde_json::from_str(&read.execute(&keyset_next).unwrap().result.content).unwrap();
        let keyset_messages = keyset_page["messages"].as_array().unwrap();
        assert_eq!(keyset_page["total_posts"], 4);
        assert_eq!(keyset_messages.len(), 3);
        assert!(
            keyset_messages
                .iter()
                .all(|item| item["post_id"] != page["messages"][0]["post_id"]),
            "keyset continuation must exclude the anchor"
        );
        assert!(
            keyset_messages
                .iter()
                .any(|item| item["post_id"] == fourth["post_id"]),
            "keyset continuation must include posts added after the first page"
        );
        assert!(keyset_page["next_after_post_id"].is_null());
        let unknown_anchor = ToolUse::new(
            ToolUseId::new("channel-read-keyset-unknown").unwrap(),
            "ReadAgentChannel",
            serde_json::json!({"channel_id":channel_id,"after_post_id":"f".repeat(64)}).to_string(),
        )
        .unwrap();
        assert!(
            read.execute(&unknown_anchor).is_err(),
            "unknown keyset anchors must fail closed"
        );
        let conflicting_cursor=ToolUse::new(ToolUseId::new("channel-read-keyset-cursor-conflict").unwrap(),"ReadAgentChannel",serde_json::json!({"channel_id":channel_id,"cursor":1,"after_post_id":page["messages"][0]["post_id"]}).to_string()).unwrap();
        assert!(
            read.execute(&conflicting_cursor).is_err(),
            "offset and keyset cursors cannot be combined"
        );
        let search_call = ToolUse::new(
            ToolUseId::new("channel-search").unwrap(),
            "ReadAgentChannel",
            serde_json::json!({"channel_id":channel_id,"query":"REVIEW COMPLETE"}).to_string(),
        )
        .unwrap();
        let search: serde_json::Value =
            serde_json::from_str(&read.execute(&search_call).unwrap().result.content).unwrap();
        assert_eq!(search["query"], "REVIEW COMPLETE");
        assert_eq!(search["total_posts"], 1);
        assert_eq!(
            search["messages"].as_array().unwrap()[0]["message"],
            "review complete"
        );
        let thread_call = ToolUse::new(
            ToolUseId::new("channel-thread-read").unwrap(),
            "ReadAgentChannel",
            serde_json::json!({"channel_id":channel_id,"thread_root":post_output["post_id"]})
                .to_string(),
        )
        .unwrap();
        let thread: serde_json::Value =
            serde_json::from_str(&read.execute(&thread_call).unwrap().result.content).unwrap();
        assert_eq!(
            thread["total_posts"], 3,
            "thread history must include replies nested below direct replies"
        );
        assert!(thread["messages"].as_array().unwrap().iter().any(|item|item["post_id"]==post_output["post_id"] && item["reply_to"].is_null()));
        assert!(
            thread["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["post_id"] == reply["post_id"]
                    && item["reply_to"] == post_output["post_id"])
        );
        assert!(
            thread["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["post_id"] == nested["post_id"]
                    && item["reply_to"] == reply["post_id"])
        );

        let owner_leave = super::UnsubscribeAgentChannelTool(handles.clone(), owner_scope.clone());
        let owner_leave_call = ToolUse::new(
            ToolUseId::new("owner-channel-leave").unwrap(),
            "UnsubscribeAgentChannel",
            serde_json::json!({"channel_id":channel_id}).to_string(),
        )
        .unwrap();
        owner_leave.execute(&owner_leave_call).unwrap();
        let child_leave = super::UnsubscribeAgentChannelTool(handles.clone(), child_scope.clone());
        let child_leave_call = ToolUse::new(
            ToolUseId::new("child-channel-leave").unwrap(),
            "UnsubscribeAgentChannel",
            serde_json::json!({"channel_id":channel_id}).to_string(),
        )
        .unwrap();
        child_leave.execute(&child_leave_call).unwrap();
        let former_member_list = super::ListAgentChannelsTool(handles.clone(), owner_scope.clone());
        let former_channels: serde_json::Value = serde_json::from_str(
            &former_member_list
                .execute(
                    &ToolUse::new(
                        ToolUseId::new("former-member-channel-list").unwrap(),
                        "ListAgentChannels",
                        "{}",
                    )
                    .unwrap(),
                )
                .unwrap()
                .result
                .content,
        )
        .unwrap();
        let former_channel = former_channels["channels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["channel_id"] == channel_id)
            .unwrap();
        assert_eq!(former_channel["active_member_count"], 0);
        assert_eq!(former_channel["historical_member_count"], 2);
        assert_eq!(former_channel["archived"], true);
        let former_history = super::ReadAgentChannelTool(handles.clone(), owner_scope.clone());
        let former_history_call = ToolUse::new(
            ToolUseId::new("former-member-channel-history").unwrap(),
            "ReadAgentChannel",
            serde_json::json!({"channel_id":channel_id}).to_string(),
        )
        .unwrap();
        let former_history_output: serde_json::Value = serde_json::from_str(
            &former_history
                .execute(&former_history_call)
                .unwrap()
                .result
                .content,
        )
        .unwrap();
        assert_eq!(
            former_history_output["total_posts"], 4,
            "former members retain read access proven by their durable channel copies"
        );

        let mut sibling_context = owner_context.clone();
        sibling_context.agent_worker_name = Some(sibling_id.as_str().to_string());
        let sibling_scope = super::AgentToolScope::for_context(&sibling_context).unwrap();
        let sibling_read = super::ReadAgentChannelTool(handles.clone(), sibling_scope.clone());
        let sibling_history_call = ToolUse::new(
            ToolUseId::new("uninvited-sibling-channel-history").unwrap(),
            "ReadAgentChannel",
            serde_json::json!({"channel_id":channel_id}).to_string(),
        )
        .unwrap();
        assert!(
            sibling_read.execute(&sibling_history_call).is_err(),
            "a sibling with no current or historical membership cannot inspect archived posts"
        );
        let join = super::SubscribeAgentChannelTool(handles.clone(), sibling_scope);
        let join_call = ToolUse::new(
            ToolUseId::new("sibling-channel-join").unwrap(),
            "SubscribeAgentChannel",
            serde_json::json!({"channel_id":channel_id,"agent_id":sibling_id.as_str()}).to_string(),
        )
        .unwrap();
        assert!(
            join.execute(&join_call).is_err(),
            "a sibling cannot join a channel without an ancestor invitation"
        );

        // The main conversation can deliberately create a different channel that
        // crosses branches and is explicit about both enrolled recipients.
        let main_scope =
            super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap();
        let main_create = super::CreateAgentChannelTool(handles.clone(), main_scope.clone());
        let main_create_call = ToolUse::new(
            ToolUseId::new("main-channel-create").unwrap(),
            "CreateAgentChannel",
            serde_json::json!({"name":"team","agent_ids":[child_id.as_str(),sibling_id.as_str()]})
                .to_string(),
        )
        .unwrap();
        let main_channel: serde_json::Value = serde_json::from_str(
            &main_create
                .execute(&main_create_call)
                .unwrap()
                .result
                .content,
        )
        .unwrap();
        let main_post = super::PostAgentChannelTool(handles.clone(), main_scope.clone());
        let main_post_call = ToolUse::new(
            ToolUseId::new("main-channel-post").unwrap(),
            "PostAgentChannel",
            serde_json::json!({"channel_id":main_channel["channel_id"],"message":"shared review"})
                .to_string(),
        )
        .unwrap();
        let main_receipts: serde_json::Value =
            serde_json::from_str(&main_post.execute(&main_post_call).unwrap().result.content)
                .unwrap();
        assert_eq!(main_receipts["queued_count"], 2);
        let main_read = super::ReadAgentChannelTool(handles.clone(), main_scope.clone());
        let main_history = ToolUse::new(
            ToolUseId::new("main-channel-read").unwrap(),
            "ReadAgentChannel",
            serde_json::json!({"channel_id":main_channel["channel_id"]}).to_string(),
        )
        .unwrap();
        let main_history: serde_json::Value =
            serde_json::from_str(&main_read.execute(&main_history).unwrap().result.content)
                .unwrap();
        assert_eq!(main_history["total_posts"], 1);

        let reopened = super::SessionAgentHandles::new(
            &session,
            handles.task_snapshot_path().parent().unwrap().to_path_buf(),
        )
        .unwrap();
        let restored = super::ListAgentChannelsTool(reopened, owner_scope);
        let restored_list: serde_json::Value = serde_json::from_str(
            &restored
                .execute(
                    &ToolUse::new(
                        ToolUseId::new("channel-list-restored").unwrap(),
                        "ListAgentChannels",
                        "{}",
                    )
                    .unwrap(),
                )
                .unwrap()
                .result
                .content,
        )
        .unwrap();
        assert_eq!(
            restored_list["count"], 2,
            "both descendant-owned and cross-branch channels survive session restore"
        );
        assert!(
            restored_list["channels"]
                .as_array()
                .unwrap()
                .iter()
                .any(|channel| channel["channel_id"] == channel_id)
        );
        assert!(
            restored_list["channels"]
                .as_array()
                .unwrap()
                .iter()
                .any(|channel| channel["channel_id"] == main_channel["channel_id"])
        );
        for (event, id) in [
            ("archive-root", &root_id),
            ("archive-owner", &owner_id),
            ("archive-child", &child_id),
            ("archive-sibling", &sibling_id),
        ] {
            handles.control_plane.complete(event, id, None).unwrap();
        }
        let archived_list = super::ListAgentChannelsTool(handles.clone(), main_scope.clone());
        let archived: serde_json::Value = serde_json::from_str(
            &archived_list
                .execute(
                    &ToolUse::new(
                        ToolUseId::new("channel-list-archived").unwrap(),
                        "ListAgentChannels",
                        "{}",
                    )
                    .unwrap(),
                )
                .unwrap()
                .result
                .content,
        )
        .unwrap();
        let archived_review = archived["channels"]
            .as_array()
            .unwrap()
            .iter()
            .find(|channel| channel["channel_id"] == channel_id)
            .unwrap();
        assert_eq!(
            archived_review["member_count"], 0,
            "legacy member_count continues to mean currently active members"
        );
        assert_eq!(archived_review["active_member_count"], 0);
        assert_eq!(archived_review["historical_member_count"], 2);
        assert_eq!(archived_review["archived"], true);
        assert!(
            archived_review["historical_agent_ids"]
                .as_array()
                .unwrap()
                .iter()
                .any(|id| id == owner_id.as_str())
        );
        let archived_read = super::ReadAgentChannelTool(handles.clone(), main_scope);
        let archived_history: serde_json::Value = serde_json::from_str(
            &archived_read
                .execute(
                    &ToolUse::new(
                        ToolUseId::new("channel-read-archived").unwrap(),
                        "ReadAgentChannel",
                        serde_json::json!({"channel_id":channel_id}).to_string(),
                    )
                    .unwrap(),
                )
                .unwrap()
                .result
                .content,
        )
        .unwrap();
        assert_eq!(
            archived_history["total_posts"], 4,
            "main conversation can still browse durable history after every member terminates"
        );
        drop(handles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn list_agents_reports_pending_message_counts_only_for_visible_descendants() {
        let root =
            std::env::temp_dir().join(format!("poem-list-agent-queue-{}", uuid::Uuid::new_v4()));
        let handles = super::SessionAgentHandles::new(
            &SessionId::new("list-agent-queue-session").unwrap(),
            root.join("tasks"),
        )
        .unwrap();
        let root_id = AgentId::new("queue-root").unwrap();
        let caller_id = AgentId::new("queue-caller").unwrap();
        let child_id = AgentId::new("queue-child").unwrap();
        let sibling_id = AgentId::new("queue-sibling").unwrap();
        let make_spec = |id: &AgentId| AgentSpec {
            id: id.clone(),
            role: "test".into(),
            prompt: "PRIVATE_PROMPT".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        handles
            .control_plane
            .launch("queue-root-launch", None, make_spec(&root_id))
            .unwrap();
        handles
            .control_plane
            .launch("queue-caller-launch", Some(&root_id), make_spec(&caller_id))
            .unwrap();
        handles
            .control_plane
            .launch("queue-child-launch", Some(&caller_id), make_spec(&child_id))
            .unwrap();
        handles
            .control_plane
            .launch(
                "queue-sibling-launch",
                Some(&root_id),
                make_spec(&sibling_id),
            )
            .unwrap();
        handles
            .control_plane
            .queue_pending(
                "queue-to-caller",
                "queue-message-caller",
                &caller_id,
                "PRIVATE_CALLER_BODY",
            )
            .unwrap();
        handles
            .control_plane
            .queue_pending(
                "queue-to-child",
                "queue-message-child",
                &child_id,
                "PRIVATE_CHILD_BODY",
            )
            .unwrap();
        handles
            .control_plane
            .queue_pending(
                "queue-to-sibling",
                "queue-message-sibling",
                &sibling_id,
                "PRIVATE_SIBLING_BODY",
            )
            .unwrap();

        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some(caller_id.as_str().to_string());
        let scoped = super::ListAgentsTool(
            handles.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        let call = ToolUse::new(
            ToolUseId::new("list-agent-queue").unwrap(),
            "ListAgents",
            "{}",
        )
        .unwrap();
        let output: serde_json::Value =
            serde_json::from_str(&scoped.execute(&call).unwrap().result.content).unwrap();
        assert_eq!(output["count"], 1);
        assert_eq!(output["agents"][0]["agent_id"], child_id.as_str());
        assert_eq!(output["agents"][0]["pending_message_count"], 1);
        assert!(
            !output.to_string().contains("PRIVATE_"),
            "queue counts must not expose message bodies or prompts"
        );

        let main = super::ListAgentsTool(
            handles.clone(),
            super::AgentToolScope::for_context(&crate::CliContext::snapshot()).unwrap(),
        );
        let all: serde_json::Value =
            serde_json::from_str(&main.execute(&call).unwrap().result.content).unwrap();
        let counts = all["agents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|agent| {
                (
                    agent["agent_id"].as_str().unwrap(),
                    agent["pending_message_count"].as_u64().unwrap(),
                )
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(counts.get(caller_id.as_str()), Some(&1));
        assert_eq!(counts.get(child_id.as_str()), Some(&1));
        assert_eq!(counts.get(sibling_id.as_str()), Some(&1));

        let child_message = handles
            .control_plane
            .lease_next_pending("queue-child-lease", &child_id)
            .unwrap()
            .unwrap();
        handles
            .control_plane
            .ack_pending("queue-child-ack", &child_id, child_message.message_id)
            .unwrap();
        let after_ack: serde_json::Value =
            serde_json::from_str(&main.execute(&call).unwrap().result.content).unwrap();
        let child_after_ack = after_ack["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|agent| agent["agent_id"] == child_id.as_str())
            .unwrap();
        assert_eq!(
            child_after_ack["pending_message_count"], 0,
            "count reflects the actual queue after durable ack"
        );

        drop(handles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn wait_agent_message_returns_receipt_and_enforces_the_callers_agent_subtree() {
        let root = std::env::temp_dir().join(format!("poem-wait-message-{}", uuid::Uuid::new_v4()));
        let handles = super::SessionAgentHandles::new(
            &SessionId::new("wait-message-session").unwrap(),
            root.join("tasks"),
        )
        .unwrap();
        let root_id = AgentId::new("root").unwrap();
        let caller_id = AgentId::new("caller").unwrap();
        let target_id = AgentId::new("target").unwrap();
        let sibling_id = AgentId::new("sibling").unwrap();
        let make_spec = |id: &AgentId| AgentSpec {
            id: id.clone(),
            role: "test".into(),
            prompt: "private prompt".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        handles
            .control_plane
            .launch("wait-message-root", None, make_spec(&root_id))
            .unwrap();
        handles
            .control_plane
            .launch("wait-message-caller", Some(&root_id), make_spec(&caller_id))
            .unwrap();
        handles
            .control_plane
            .launch(
                "wait-message-target",
                Some(&caller_id),
                make_spec(&target_id),
            )
            .unwrap();
        handles
            .control_plane
            .launch(
                "wait-message-sibling",
                Some(&root_id),
                make_spec(&sibling_id),
            )
            .unwrap();
        handles
            .control_plane
            .queue_pending(
                "wait-message-queue-target",
                "receipt-target",
                &target_id,
                "secret message body",
            )
            .unwrap();
        handles
            .control_plane
            .queue_pending(
                "wait-message-queue-sibling",
                "receipt-sibling",
                &sibling_id,
                "sibling body",
            )
            .unwrap();

        let mut context = crate::CliContext::snapshot();
        context.agent_worker_name = Some(caller_id.as_str().to_string());
        let tool = super::WaitAgentMessageTool(
            handles.clone(),
            super::AgentToolScope::for_context(&context).unwrap(),
        );
        let queued = tool
            .execute(&wait_message_call(
                r#"{"agent_id":"target","message_id":"receipt-target","timeout_ms":0}"#,
            ))
            .unwrap();
        let queued: serde_json::Value = serde_json::from_str(&queued.result.content).unwrap();
        assert_eq!(queued["status"], "queued");
        assert_eq!(queued["acknowledged"], false);
        assert!(!queued.to_string().contains("secret message body"));
        assert!(
            tool.execute(&wait_message_call(
                r#"{"agent_id":"sibling","message_id":"receipt-sibling","timeout_ms":0}"#,
            ))
            .is_err(),
            "a child cannot observe a sibling's message receipt"
        );

        let control_plane = handles.control_plane.clone();
        let target_for_delivery = target_id.clone();
        let delivery = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let message = control_plane
                .lease_next_pending("wait-message-lease", &target_for_delivery)
                .unwrap()
                .unwrap();
            control_plane
                .ack_pending("wait-message-ack", &target_for_delivery, message.message_id)
                .unwrap();
        });
        let acknowledged = tool
            .execute(&wait_message_call(
                r#"{"agent_id":"target","message_id":"receipt-target","timeout_ms":1000}"#,
            ))
            .unwrap();
        delivery.join().unwrap();
        let acknowledged: serde_json::Value =
            serde_json::from_str(&acknowledged.result.content).unwrap();
        assert_eq!(acknowledged["status"], "acknowledged");
        assert_eq!(acknowledged["acknowledged"], true);
        assert_eq!(acknowledged["delivery_attempts"], 1);

        drop(handles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_cancel_stops_the_live_query_and_durable_worker() {
        let root =
            std::env::temp_dir().join(format!("poem-shared-cancel-{}", uuid::Uuid::new_v4()));
        let handles = super::SessionAgentHandles::new(
            &SessionId::new("cancel-session").unwrap(),
            root.join("tasks"),
        )
        .unwrap();
        let id = AgentId::new("cancel-worker").unwrap();
        handles
            .control_plane
            .launch(
                "launch-cancel-worker",
                None,
                AgentSpec {
                    id: id.clone(),
                    role: "test".into(),
                    prompt: "wait".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        let token = poem_core::CancellationToken::new();
        handles
            .active_agent_cancellations
            .lock()
            .unwrap()
            .insert(id.clone(), token.clone());
        handles.cancel_agent(&id).unwrap();
        assert!(token.is_cancelled());
        assert_eq!(
            handles
                .orchestrator
                .lock()
                .unwrap()
                .get(&id)
                .unwrap()
                .status,
            AgentStatus::Cancelled
        );
        drop(handles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn shared_cancel_cascades_to_descendant_workers_and_their_live_queries() {
        let root =
            std::env::temp_dir().join(format!("poem-shared-cancel-tree-{}", uuid::Uuid::new_v4()));
        let handles = super::SessionAgentHandles::new(
            &SessionId::new("cancel-tree-session").unwrap(),
            root.join("tasks"),
        )
        .unwrap();
        let root_id = AgentId::new("cancel-root").unwrap();
        let child_id = AgentId::new("cancel-child").unwrap();
        let grandchild_id = AgentId::new("cancel-grandchild").unwrap();
        let make_spec = |id: &AgentId| AgentSpec {
            id: id.clone(),
            role: "test".into(),
            prompt: "wait".into(),
            background: true,
            capabilities: Vec::new(),
            subscriptions: Vec::new(),
            max_runtime_secs: None,
            max_message_rounds: None,
        };
        handles
            .control_plane
            .launch("launch-cancel-root", None, make_spec(&root_id))
            .unwrap();
        handles
            .control_plane
            .launch("launch-cancel-child", Some(&root_id), make_spec(&child_id))
            .unwrap();
        handles
            .control_plane
            .launch(
                "launch-cancel-grandchild",
                Some(&child_id),
                make_spec(&grandchild_id),
            )
            .unwrap();

        let tokens = [root_id.clone(), child_id.clone(), grandchild_id.clone()]
            .into_iter()
            .map(|id| {
                let token = poem_core::CancellationToken::new();
                handles
                    .active_agent_cancellations
                    .lock()
                    .unwrap()
                    .insert(id, token.clone());
                token
            })
            .collect::<Vec<_>>();

        handles.cancel_agent(&root_id).unwrap();

        assert!(
            tokens
                .iter()
                .all(poem_core::CancellationToken::is_cancelled)
        );
        let orchestrator = handles.orchestrator.lock().unwrap();
        for id in [&root_id, &child_id, &grandchild_id] {
            assert_eq!(orchestrator.get(id).unwrap().status, AgentStatus::Cancelled);
        }
        drop(orchestrator);
        drop(handles);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn registry_read_views_recover_after_lock_poison() {
        let registry = SessionAgentStateRegistry::default();
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _map = registry.inner.lock().expect("initial registry lock");
            panic!("poison registry lock");
        }));

        let session_id = SessionId::new("missing-after-poison").unwrap();
        assert!(registry.all_session_handles().is_empty());
        assert!(registry.existing_handles_for_session(&session_id).is_none());
        assert!(format!("{registry:?}").contains("session_count: 0"));
    }

    #[test]
    fn session_handles_restore_durable_agent_orchestrator_after_registry_restart() {
        let root = std::env::temp_dir().join(format!(
            "poem-session-agent-state-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        let session_id = SessionId::new("durable-session-agent-state").expect("valid session id");
        let first_registry = SessionAgentStateRegistry::default();
        let first_handles = first_registry
            .handles_for_session(&session_id, root.join("tasks"))
            .unwrap();
        first_handles
            .supervisor
            .commit("create-agent", "fork", |orchestrator| {
                let id = AgentId::new("durable-agent").expect("valid agent id");
                orchestrator.fork(
                    AgentSpec {
                        id: id.clone(),
                        role: "reviewer".to_string(),
                        prompt: "review".to_string(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                    true,
                )?;
                orchestrator.run(&id, false, std::time::Duration::from_secs(1))
            })
            .expect("persist agent run");
        drop(first_handles);
        drop(first_registry);

        let second_registry = SessionAgentStateRegistry::default();
        let second_handles = second_registry
            .handles_for_session(&session_id, root.join("tasks"))
            .unwrap();
        let snapshot = second_handles
            .supervisor
            .snapshot()
            .expect("recover snapshot");
        assert_eq!(snapshot.runs.len(), 1);
        assert_eq!(snapshot.runs[0].spec.id.as_str(), "durable-agent");
        assert_eq!(snapshot.runs[0].status, AgentStatus::Running);
        assert_eq!(
            second_handles
                .supervisor
                .pending_sequences()
                .expect("pending sequence"),
            vec![1]
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn session_work_graph_restores_task_todo_agent_state_from_one_session_root() {
        let root = std::env::temp_dir().join(format!(
            "poem-session-work-graph-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        let tasks_root = root.join("tool-results").join("tasks");
        let session_id = SessionId::new("session-work-graph").expect("valid session id");
        let first_registry = SessionAgentStateRegistry::default();
        let first_handles = first_registry
            .handles_for_session(&session_id, tasks_root.clone())
            .unwrap();
        let agent_id = AgentId::new("agent-owner").expect("valid agent id");
        first_handles
            .supervisor
            .commit("work-graph-agent", "fork", |orchestrator| {
                orchestrator.fork(
                    AgentSpec {
                        id: agent_id.clone(),
                        role: "builder".to_string(),
                        prompt: "build".to_string(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                    true,
                )?;
                orchestrator.run(&agent_id, false, std::time::Duration::from_secs(1))
            })
            .expect("persist agent");
        {
            let mut manager = first_handles.task_manager.lock().expect("task manager");
            manager
                .create_detailed(
                    TaskId::new("task-build").expect("valid task id"),
                    "Build",
                    "build workspace",
                    None,
                    Some(agent_id.as_str().to_string()),
                    TaskKind::Agent,
                    false,
                )
                .expect("create task");
        }
        first_handles.persist_tasks().expect("persist tasks");
        FileTodoStorage::new(first_handles.todo_storage_path())
            .write_todos(&[TodoItem {
                id: "todo-verify".to_string(),
                content: "Verify build".to_string(),
                completed: false,
                status: "pending".to_string(),
                active_form: "Verifying build".to_string(),
            }])
            .expect("persist todos");
        drop(first_handles);
        drop(first_registry);

        let second_registry = SessionAgentStateRegistry::default();
        let second_handles = second_registry
            .handles_for_session(&session_id, tasks_root)
            .unwrap();
        let snapshot = second_handles
            .work_graph_snapshot(&session_id)
            .expect("restore work graph");
        assert_eq!(snapshot.tasks.len(), 1);
        assert_eq!(snapshot.todos.len(), 1);
        assert_eq!(snapshot.agents.len(), 1);
        assert_eq!(
            snapshot
                .graph
                .nodes()
                .filter(|node| node.kind == WorkNodeKind::Task)
                .count(),
            1
        );
        assert!(snapshot.graph.edges().iter().any(|edge| {
            edge.kind == WorkEdgeKind::Owns
                && edge.from.as_str() == "agent:agent-owner"
                && edge.to.as_str() == "task:task-build"
        }));

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn corrupt_task_snapshot_fails_without_registering_empty_session_state() {
        let root = std::env::temp_dir().join(format!(
            "poem-session-agent-corrupt-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after unix epoch")
                .as_nanos()
        ));
        let tasks_root = root.join("tasks");
        std::fs::create_dir_all(&tasks_root).unwrap();
        std::fs::write(tasks_root.join("tasks.json"), b"{not valid json").unwrap();
        let session_id = SessionId::new("corrupt-session-agent-state").unwrap();
        let registry = SessionAgentStateRegistry::default();

        let error = registry
            .handles_for_session(&session_id, tasks_root)
            .err()
            .expect("corrupt snapshot must fail");

        assert!(error.contains("TaskManager"));
        assert!(registry.existing_handles_for_session(&session_id).is_none());
        let _ = std::fs::remove_dir_all(root);
    }
}
