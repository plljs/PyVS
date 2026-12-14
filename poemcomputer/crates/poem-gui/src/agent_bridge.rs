fn agent_key(parent: &str, id: &str) -> String {
    serde_json::to_string(&(parent, id)).expect("string key serialization")
}

use crate::commands::config::AppConfig;
use parking_lot::Mutex;
use poem_agent::AgentId;
use poem_cli::session_agent_state::SessionAgentHandles;
use poem_i18n::t_with_params;
use poem_protocol::{QueryEvent, SessionId};
use poem_tools::additional_tools::{AgentLaunchRequest as CoreAgentLaunchRequest, AgentRuntime};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiAgentProgress {
    pub tool_use_count: u32,
    pub token_count: u64,
    pub last_activity: String,
    pub recent_activities: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiAgentStatus {
    pub id: String,
    pub name: String,
    pub status: String,
    pub current_task: Option<String>,
    pub progress: Option<GuiAgentProgress>,
    pub started_at: Option<i64>,
    pub role: Option<String>,
    pub output: Option<String>,
    pub error: Option<String>,
    pub unread_count: usize,
    pub pending_messages: usize,
    pub backgrounded: bool,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiAgentSnapshot {
    pub total_workers: u32,
    pub active_workers: u32,
    pub completed_tasks: u32,
    pub failed_tasks: u32,
}

fn subagent_event_json(event: &QueryEvent) -> serde_json::Value {
    poem_cli::subagent_transcript::event_json(event)
}

/// 状态投影中仍可接收消息或等待调度的 Agent。
///
/// `waiting_for_message` 是非终止状态：后台 Agent 可能暂时休眠，等待主 Agent
/// 通过 SendMessage/继续操作投递下一轮输入。若只把 running/working 当作活跃状态，
/// GUI 会把该 Agent 从默认列表过滤掉，主 Agent 也无法再观察或继续它。
fn is_agent_active_status(status: &str) -> bool {
    matches!(
        status,
        "pending" | "running" | "working" | "waiting_for_message" | "waiting"
    )
}

fn is_terminal_agent_status(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "stopped" | "killed" | "cancelled"
    )
}

/// Live event buffers are kept for replay; above this many agents, finished
/// ones are evicted oldest-first.
const MAX_LIVE_EVENT_AGENTS: usize = 64;

pub(crate) const SUBAGENT_MESSAGE_MAX: usize = 32 * 1024;

pub(crate) fn validate_subagent_message(message: &str) -> Result<(), String> {
    if message.trim().is_empty() {
        return Err("missing message".into());
    }
    if message.len() > SUBAGENT_MESSAGE_MAX {
        return Err(format!(
            "message too long (max {SUBAGENT_MESSAGE_MAX} bytes)"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchAgentRequest {
    pub description: String,
    pub prompt: String,
    pub role: Option<String>,
    pub background: Option<bool>,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchAgentResponse {
    pub agent_id: String,
    pub description: String,
}

#[derive(Debug, Clone)]
struct AgentProgressState {
    tool_use_count: u32,
    token_count: u64,
    last_activity: String,
    recent_activities: Vec<String>,
}

impl AgentProgressState {
    fn new(activity: impl Into<String>) -> Self {
        Self {
            tool_use_count: 0,
            token_count: 0,
            last_activity: activity.into(),
            recent_activities: Vec::new(),
        }
    }

    fn push_activity(&mut self, activity: impl Into<String>) {
        let activity = activity.into();
        self.last_activity = activity.clone();
        self.recent_activities.insert(0, activity);
        if self.recent_activities.len() > 5 {
            self.recent_activities.pop();
        }
    }
}

#[derive(Debug, Clone)]
struct AgentUiState {
    id: String,
    name: String,
    role: String,
    status: String,
    current_task: Option<String>,
    started_at: i64,
    progress: AgentProgressState,
    session_id: Option<String>,
    output: Option<String>,
    error: Option<String>,
    backgrounded: bool,
}

/// `QueryEvent::Finished` is emitted per query, not when the worker terminates,
/// so only promote a state that is still "running" and never overwrite a
/// terminal state (failed / stopped / cancelled).
fn apply_worker_query_finished(state: &mut AgentUiState) {
    if state.status == "running" {
        state.status = "completed".to_string();
        state.progress.push_activity("子 Agent 已完成");
    }
}

pub struct GuiAgentBridge {
    ui_state: Arc<Mutex<BTreeMap<String, AgentUiState>>>,
    runtime_handles_by_worker: Arc<Mutex<BTreeMap<String, SessionAgentHandles>>>,
    live_events: Arc<Mutex<BTreeMap<String, Vec<serde_json::Value>>>>,
    working_directory: Arc<Mutex<Option<PathBuf>>>,
    session_agent_state: poem_cli::session_agent_state::SessionAgentStateRegistry,
    gui_runtime: Arc<poem_gui_core::GuiRuntime>,
    last_discovery: Arc<Mutex<Option<std::time::Instant>>>,
    recovered_sessions: Arc<Mutex<std::collections::HashSet<String>>>,
}

impl GuiAgentBridge {
    fn clone_for_callback(&self) -> Self {
        Self {
            ui_state: self.ui_state.clone(),
            runtime_handles_by_worker: self.runtime_handles_by_worker.clone(),
            live_events: self.live_events.clone(),
            working_directory: self.working_directory.clone(),
            session_agent_state: self.session_agent_state.clone(),
            gui_runtime: self.gui_runtime.clone(),
            last_discovery: self.last_discovery.clone(),
            recovered_sessions: self.recovered_sessions.clone(),
        }
    }
}

/// 将 Coordinator 的稳定 Worker ID 映射到 GUI supervisor 的真实 Agent ID。
#[derive(Clone)]
pub struct GuiCoordinatorRuntime {
    bridge: Arc<GuiAgentBridge>,
    app_config: AppConfig,
    app_handle: AppHandle,
    session_id: Option<String>,
    worker_ids: Arc<Mutex<BTreeMap<String, String>>>,
}

impl GuiCoordinatorRuntime {
    pub fn new(
        bridge: Arc<GuiAgentBridge>,
        app_config: AppConfig,
        app_handle: AppHandle,
        session_id: Option<String>,
    ) -> Self {
        Self {
            bridge,
            app_config,
            app_handle,
            session_id,
            worker_ids: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    /// 构造与当前 GUI Agent bridge 共用生命周期状态的 Coordinator。
    pub fn coordinator(&self, config: poem_agent::CoordinatorConfig) -> poem_agent::Coordinator {
        poem_agent::Coordinator::with_runtime(config, Arc::new(self.clone()))
    }

    fn runtime_worker_id(&self, coordinator_worker_id: &str) -> Result<String, String> {
        self.worker_ids
            .lock()
            .get(coordinator_worker_id)
            .cloned()
            .ok_or_else(|| format!("GUI worker mapping not found for {coordinator_worker_id}"))
    }
}

#[async_trait::async_trait]
impl poem_agent::CoordinatorRuntime for GuiCoordinatorRuntime {
    async fn launch_worker(
        &self,
        request: poem_agent::CoordinatorLaunchRequest,
    ) -> Result<poem_agent::CoordinatorRuntimeLaunch, String> {
        let output = self
            .bridge
            .launch_worker(
                LaunchAgentRequest {
                    description: request.description,
                    prompt: request.prompt,
                    role: Some(request.agent_type),
                    background: Some(true),
                    session_id: self.session_id.clone(),
                },
                self.app_config.clone(),
                self.app_handle.clone(),
            )
            .await?;
        self.worker_ids
            .lock()
            .insert(request.worker_id, output.agent_id.clone());
        Ok(poem_agent::CoordinatorRuntimeLaunch {
            task_id: Some(output.agent_id),
        })
    }

    async fn continue_worker(&self, worker_id: &str, message: String) -> Result<(), String> {
        let runtime_id = self.runtime_worker_id(worker_id)?;
        self.bridge.continue_worker(runtime_id, message).await
    }

    async fn stop_worker(&self, worker_id: &str) -> Result<(), String> {
        let runtime_id = self.runtime_worker_id(worker_id)?;
        self.bridge.stop_worker(runtime_id).await?;
        self.worker_ids.lock().remove(worker_id);
        Ok(())
    }
}

impl GuiAgentBridge {
    pub fn new() -> Self {
        Self::with_session_agent_state(Default::default())
    }

    pub fn with_session_agent_state(
        session_agent_state: poem_cli::session_agent_state::SessionAgentStateRegistry,
    ) -> Self {
        let gui_runtime = Arc::new(poem_gui_core::GuiRuntime::new(None));
        Self {
            ui_state: Arc::new(Mutex::new(BTreeMap::new())),
            runtime_handles_by_worker: Arc::new(Mutex::new(BTreeMap::new())),
            live_events: Arc::new(Mutex::new(BTreeMap::new())),
            working_directory: Arc::new(Mutex::new(None)),
            session_agent_state,
            gui_runtime,
            last_discovery: Arc::new(Mutex::new(None)),
            recovered_sessions: Arc::new(Mutex::new(Default::default())),
        }
    }

    pub fn with_runtime(gui_runtime: Arc<poem_gui_core::GuiRuntime>) -> Self {
        Self {
            ui_state: Arc::new(Mutex::new(BTreeMap::new())),
            runtime_handles_by_worker: Arc::new(Mutex::new(BTreeMap::new())),
            live_events: Arc::new(Mutex::new(BTreeMap::new())),
            working_directory: Arc::new(Mutex::new(None)),
            session_agent_state: gui_runtime.session_agent_state.clone(),
            gui_runtime,
            last_discovery: Arc::new(Mutex::new(None)),
            recovered_sessions: Arc::new(Mutex::new(Default::default())),
        }
    }

    pub fn forget_session(&self, parent: &str) {
        self.ui_state
            .lock()
            .retain(|_, state| state.session_id.as_deref() != Some(parent));
        self.live_events.lock().retain(|key, _| {
            !serde_json::from_str::<(String, String)>(key).is_ok_and(|(owner, _)| owner == parent)
        });
        self.runtime_handles_by_worker.lock().retain(|key, _| {
            !serde_json::from_str::<(String, String)>(key).is_ok_and(|(owner, _)| owner == parent)
        });
        *self.last_discovery.lock() = None;
    }

    pub fn set_working_directory(&self, working_dir: impl Into<PathBuf>) {
        let working_dir = working_dir.into();
        *self.working_directory.lock() = Some(working_dir);
        *self.last_discovery.lock() = None;
    }

    /// 返回最近一轮运行的实时事件，供工作区挂载晚于 Agent 启动时回放。
    pub fn live_events(
        &self,
        agent_id: &str,
        parent: Option<&str>,
    ) -> Result<Vec<serde_json::Value>, String> {
        let buffers = self.live_events.lock();
        if let Some(parent) = parent {
            return Ok(buffers
                .get(&agent_key(parent, agent_id))
                .cloned()
                .unwrap_or_default());
        }
        let mut matches = buffers.iter().filter(|(key, _)| {
            serde_json::from_str::<(String, String)>(key).is_ok_and(|(_, id)| id == agent_id)
        });
        let first = matches
            .next()
            .map(|(_, events)| events.clone())
            .unwrap_or_default();
        if matches.next().is_some() {
            return Err("ambiguous agent; parentSessionId is required".into());
        }
        Ok(first)
    }

    /// Publish a child query event to both the live UI stream and the bounded
    /// replay buffer. This is also used for children launched by the main
    /// Agent tool, not only children launched directly from the GUI bridge.
    pub fn publish_query_event(
        &self,
        app: &AppHandle,
        parent: &str,
        generation: &str,
        agent_id: &str,
        event: &QueryEvent,
    ) {
        if !poem_session::root_registry::generation_is_current(parent, generation) {
            return;
        }
        let event_json = subagent_event_json(event);
        let mut buffers = self.live_events.lock();
        let buffer = buffers.entry(agent_key(parent, agent_id)).or_default();
        buffer.push(event_json.clone());
        if buffer.len() > 300 {
            let drain_count = buffer.len() - 300;
            buffer.drain(0..drain_count);
        }
        drop(buffers);
        let _ = app.emit(
            "subagent-query-event",
            serde_json::json!({
                "agentId": agent_id,
                "parentSessionId": parent,
                "event": event_json,
            }),
        );
        let _ = app.emit(
            "agent-event",
            serde_json::json!({"agentId": agent_id, "parentSessionId": parent}),
        );
    }

    pub async fn register_main_query(
        &self,
        id: String,
        prompt: String,
        session_id: Option<String>,
    ) -> Result<(), String> {
        let agent_id = AgentId::new(id.clone()).map_err(|e| e.to_string())?;
        self.upsert_ui_state(AgentUiUpdate {
            id,
            name: "Coordinator".to_string(),
            role: "coordinator".to_string(),
            status: "running".to_string(),
            current_task: Some(prompt),
            activity: t_with_params("gui.queryStarted", &[]),
            session_id,
            output: None,
            error: None,
            backgrounded: false,
        });
        let _ = agent_id;
        Ok(())
    }

    pub async fn finish_agent(
        &self,
        id: &str,
        success: bool,
        output: Option<String>,
        error: Option<String>,
    ) {
        let Ok(agent_id) = AgentId::new(id.to_string()) else {
            return;
        };
        if let Some(handles) = self.handles_for_agent(&agent_id) {
            let event_kind = if success { "finished" } else { "failed" };
            let output_for_commit = output.clone();
            let error_for_commit = error.clone();
            let _ = handles.supervisor.commit(
                format!("gui-finish:{}:{event_kind}", agent_id.as_str()),
                event_kind,
                |orchestrator| {
                    if let Some(output_text) = output_for_commit.clone() {
                        orchestrator.update_output(&agent_id, output_text)?;
                    }
                    if success {
                        orchestrator.mark_finished(&agent_id)
                    } else {
                        orchestrator.mark_failed(
                            &agent_id,
                            error_for_commit
                                .clone()
                                .unwrap_or_else(|| "agent failed".to_string()),
                        )
                    }
                },
            );
        }
        if let Some(state) = self
            .ui_state
            .lock()
            .values_mut()
            .find(|state| state.id == id)
        {
            state.status = if success { "completed" } else { "failed" }.to_string();
            state.output = output;
            state.error = error;
        }
    }

    pub async fn finish_cancelled_query(&self, id: &str) {
        let Ok(agent_id) = AgentId::new(id.to_string()) else {
            return;
        };
        if let Some(handles) = self.handles_for_agent(&agent_id) {
            let _ = handles.supervisor.commit(
                format!("gui-finish:{}:cancelled", agent_id.as_str()),
                "cancelled",
                |orchestrator| orchestrator.cancel(&agent_id),
            );
        }
        if let Some(state) = self
            .ui_state
            .lock()
            .values_mut()
            .find(|state| state.id == id)
        {
            state.status = "cancelled".to_string();
            state.error = None;
            state
                .progress
                .push_activity(poem_i18n::t("gui.queryCancelled"));
        }
    }

    pub fn increment_tool_count(&self, id: &str, activity: &str) {
        if let Some(state) = self
            .ui_state
            .lock()
            .values_mut()
            .find(|state| state.id == id)
        {
            state.progress.tool_use_count += 1;
            state.progress.push_activity(activity);
        }
    }

    pub fn increment_token_count(&self, id: &str, tokens: u64) {
        if let Some(state) = self
            .ui_state
            .lock()
            .values_mut()
            .find(|state| state.id == id)
        {
            state.progress.token_count = state.progress.token_count.saturating_add(tokens);
            state.progress.push_activity(t_with_params(
                "gui.consumedTokens",
                &[("count", &tokens.to_string())],
            ));
        }
    }

    pub async fn launch_worker(
        &self,
        request: LaunchAgentRequest,
        app_config: AppConfig,
        app_handle: AppHandle,
    ) -> Result<LaunchAgentResponse, String> {
        let bridge = self.clone_for_callback();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let runtime = tokio::runtime::Handle::try_current().ok();
        std::thread::Builder::new()
            .name("gui-agent-launch".into())
            .stack_size(32 * 1024 * 1024)
            .spawn(move || {
                let _entered = runtime.as_ref().map(|handle| handle.enter());
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    bridge.launch_worker_sync(request, app_config, app_handle)
                }))
                .unwrap_or_else(|panic| {
                    let message = panic
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_else(|| "unknown panic".into());
                    eprintln!("[gui-subagent] launch panicked: {message}");
                    Err(poem_i18n::t_with_params(
                        "gui.text.8a431b55e739",
                        &[("p0", &format!("{message}"))],
                    ))
                });
                let _ = sender.send(result);
            })
            .map_err(|error| {
                poem_i18n::t_with_params("gui.text.0d174ff89199", &[("p0", &format!("{error}"))])
            })?;
        receiver
            .await
            .map_err(|_| poem_i18n::t("gui.text.2ebec4483db9").to_string())?
    }

    fn launch_worker_sync(
        &self,
        request: LaunchAgentRequest,
        app_config: AppConfig,
        app_handle: AppHandle,
    ) -> Result<LaunchAgentResponse, String> {
        let description = request.description.trim().to_string();
        let prompt = request.prompt.trim().to_string();
        if description.is_empty() || prompt.is_empty() {
            return Err(t_with_params(
                "gui.agentDescriptionAndPromptCannotBeEmpty",
                &[],
            ));
        }
        let role = request
            .role
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("general-purpose")
            .to_string();
        let agent_definition = runtime_agent_definition(&app_config, &role)?;
        // MCP-specialized workers must run in the foreground.  Launching them
        // as background agents lets the parent model wait for an opaque
        // `async_launched` response before the child has connected, which is
        // exactly the deadlock users saw as “已分发” with no application
        // startup or tool event.  Foreground execution keeps MCP startup,
        // tool results and errors in the same request lifecycle.
        let background = if agent_definition.required_mcp_servers.is_empty() {
            request.background.unwrap_or(true)
        } else {
            false
        };

        println!(
            "[gui-subagent] launch role={} agent_type={} tools={:?} disallowed_tools={:?} permission_mode={:?} isolation={:?} model={:?} provider={}",
            role,
            agent_definition.agent_type,
            agent_definition.tools,
            agent_definition.disallowed_tools,
            agent_definition.permission_mode,
            agent_definition.isolation,
            agent_definition.model,
            app_config.provider,
        );
        let empty_tools_whitelist = agent_definition
            .tools
            .as_ref()
            .is_some_and(|tools| tools.is_empty());
        if empty_tools_whitelist {
            eprintln!(
                "[gui-subagent] WARNING agent_type={} has an EMPTY tools whitelist (tools=Some([])): this sub-agent will have NO tools. Set `tools: *` or omit the key in its definition to allow all tools.",
                agent_definition.agent_type,
            );
        }

        let worker_id = format!("gui-worker-{}", uuid::Uuid::new_v4());
        let runtime_session_id = request
            .session_id
            .as_deref()
            .and_then(|value| SessionId::new(value.to_string()).ok())
            .unwrap_or_else(SessionId::generated);
        // When the parent session already exists, run the worker in that
        // session's workspace and storage root so the transcript written here
        // is found by the read side (cli_context_for_session).
        let session_bound = self
            .gui_runtime
            .session_handler
            .get_session(runtime_session_id.as_str())
            .is_some();
        let (working_dir, session_storage_root) = if session_bound {
            let workspace = self
                .gui_runtime
                .session_handler
                .workspace_for_session(runtime_session_id.as_str())
                .unwrap_or_else(|_| PathBuf::from(&app_config.working_directory));
            let root = self
                .gui_runtime
                .session_handler
                .storage_root_for_session(runtime_session_id.as_str())
                .ok();
            (workspace, root)
        } else {
            (PathBuf::from(&app_config.working_directory), None)
        };
        let mut context = poem_gui_core::query::load_cli_context_for_gui_workspace(&working_dir)
            .map_err(|error| error.to_string())?;
        context.session_agent_state = self.session_agent_state.clone();
        if session_bound {
            context.config.insert(
                "currentSessionId".into(),
                runtime_session_id.as_str().into(),
            );
            if let Some(root) = session_storage_root {
                context.config.insert(
                    "agentTranscriptSessionsRoot".into(),
                    root.to_string_lossy().into_owned(),
                );
            }
        }
        apply_worker_api_config(&mut context, &app_config);
        let mcp_runtime = self.gui_runtime.mcp_runtime_for_context(&context)?;
        mcp_runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sync_without_startup(&context);
        for server in &agent_definition.required_mcp_servers {
            poem_cli::mcp_runtime_controller::McpRuntimeController::connect_shared_provider(
                &mcp_runtime,
                &context,
                server,
                &poem_mcp::McpRequestControl::default(),
            )
            .map_err(|error| format!("required MCP startup failed ({server}): {error}"))?;
        }
        // The process owner is shared with settings, uninstall and every session.
        context.mcp_runtime = mcp_runtime;
        context.mcp_server_manager = Some(self.gui_runtime.ide_mcp_server_manager.clone());
        let permission_callback = crate::commands::core::gui_permission_callback(
            app_handle.clone(),
            self.gui_runtime.clone(),
            runtime_session_id.as_str().to_string(),
            working_dir.to_string_lossy().to_string(),
            app_config.permission_response_timeout_secs,
            context.runtime_config_overrides.clone(),
        );
        let permission_overrides = context.runtime_config_overrides.clone();
        poem_gui_core::query::install_gui_permission_resolvers_with_overrides(
            &mut context,
            &self.gui_runtime,
            &runtime_session_id,
            Some(permission_callback),
            permission_overrides,
        );
        let handles = context.session_agent_state.handles_for_session(
            &runtime_session_id,
            session_task_output_root(&working_dir, &runtime_session_id),
        )?;
        let worker_parent = runtime_session_id.as_str().to_string();
        let worker_key = agent_key(&worker_parent, &worker_id);
        let worker_generation = handles.generation.clone();
        let event_generation = worker_generation.clone();
        let event_parent = worker_parent.clone();
        let event_key = worker_key.clone();
        let event_app = app_handle.clone();
        let event_worker = worker_id.clone();
        let live_events = self.live_events.clone();
        let bridge_for_callback = self.clone_for_callback();
        let requires_mcp = !agent_definition.required_mcp_servers.is_empty();
        let mcp_tool_events = Arc::new(AtomicUsize::new(0));
        let mcp_tool_events_for_callback = mcp_tool_events.clone();
        let mcp_call_ids = std::sync::Mutex::new(std::collections::HashSet::new());
        let callback: Arc<dyn Fn(&QueryEvent) + Send + Sync> = Arc::new(move |event| {
            if !poem_session::root_registry::generation_is_current(&event_parent, &event_generation)
            {
                return;
            }
            // 子智能体仍在产生事件：刷新父会话的进展心跳，父查询的无进展看门狗据此不误判。
            crate::commands::query_watchdog::note_session_progress(&event_parent);
            let event_json = subagent_event_json(event);
            let mut buffers = live_events.lock();
            let buffer = buffers.entry(event_key.clone()).or_default();
            buffer.push(event_json.clone());
            if buffer.len() > 300 {
                let drain_count = buffer.len() - 300;
                buffer.drain(0..drain_count);
            }
            drop(buffers);
            // Keep the status projection in sync with the actual query stream.
            // Previously the GUI only updated the final output, so an MCP
            // process could be running (or fail) while the worker appeared
            // idle with zero tool calls.
            if let Some(state) = bridge_for_callback.ui_state.lock().get_mut(&event_key) {
                match event {
                    QueryEvent::Started { .. } => {
                        state.status = "running".to_string();
                        state.error = None;
                        state.output = None;
                    }
                    QueryEvent::AssistantDelta { text } => {
                        let output = state.output.get_or_insert_with(String::new);
                        output.push_str(text);
                    }
                    QueryEvent::ToolStarted { tool_use } => {
                        if requires_mcp && tool_use.is_mcp_call() {
                            mcp_call_ids.lock().unwrap().insert(tool_use.id.clone());
                        }
                        state.progress.tool_use_count =
                            state.progress.tool_use_count.saturating_add(1);
                        state.progress.push_activity(poem_i18n::t_with_params(
                            "gui.text.e48e25246045",
                            &[("p0", &format!("{}", tool_use.name))],
                        ));
                    }
                    QueryEvent::ToolProgress { message, .. } => {
                        state.progress.push_activity(message.clone());
                    }
                    QueryEvent::Usage {
                        input_tokens,
                        output_tokens,
                    } => {
                        state.progress.token_count = state
                            .progress
                            .token_count
                            .saturating_add(input_tokens.saturating_add(*output_tokens));
                    }
                    QueryEvent::ToolFinished { result } => {
                        if requires_mcp && mcp_call_ids.lock().unwrap().remove(&result.tool_use_id)
                        {
                            if result.is_error {
                                state.error = Some(format!("MCP tool failed: {}", result.content));
                            } else {
                                mcp_tool_events_for_callback.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        if result.is_error {
                            state
                                .progress
                                .push_activity(poem_i18n::t("gui.text.72c048495d5d").to_string());
                        } else {
                            state
                                .progress
                                .push_activity(poem_i18n::t("gui.text.8339a0a7c786").to_string());
                        }
                    }
                    QueryEvent::ToolFailed { tool_use_id, error } => {
                        if requires_mcp && mcp_call_ids.lock().unwrap().remove(tool_use_id) {
                            state.error = Some(format!("MCP tool failed: {error}"));
                        }
                        state.progress.push_activity(poem_i18n::t_with_params(
                            "gui.text.23263310c45e",
                            &[("p0", &format!("{error}"))],
                        ));
                    }
                    QueryEvent::Error { error_type, .. } if error_type == "cancelled" => {
                        if state.status == "running" {
                            state.status = "cancelled".to_string();
                        }
                        state.error = None;
                        state
                            .progress
                            .push_activity(poem_i18n::t("gui.queryCancelled"));
                    }
                    QueryEvent::Error { message, .. } => {
                        state.progress.push_activity(poem_i18n::t_with_params(
                            "gui.text.2888ae4a0945",
                            &[("p0", &format!("{message}"))],
                        ));
                        state.error = Some(message.clone());
                    }
                    QueryEvent::Finished { .. } => {
                        // Query completion is not worker completion: the shared
                        // lifecycle still checks MCP results and pending messages.
                        // A running ui_state is promoted only as a fallback; the
                        // orchestrator status still wins in `statuses()` when present.
                        state
                            .progress
                            .push_activity(poem_i18n::t("gui.text.fde3127d6f96"));
                        apply_worker_query_finished(state);
                    }
                    _ => {}
                }
            }
            let _ = event_app.emit(
                "subagent-query-event",
                serde_json::json!({
                    "agentId": event_worker,
                    "parentSessionId": event_parent,
                    "event": event_json,
                }),
            );
            let _ = event_app.emit(
                "agent-event",
                serde_json::json!({"agentId": event_worker, "parentSessionId": event_parent}),
            );
        });
        let routed_bridge = self.clone_for_callback();
        let routed_app = app_handle.clone();
        let routed_worker = worker_id.clone();
        let routed_parent = worker_parent.clone();
        let routed_generation = worker_generation.clone();
        let runtime = poem_cli::agent_runtime::shared_cli_agent_runtime_with_agent_event_callback(
            Arc::new(context),
            &handles,
            Arc::new(move |agent_id, event| {
                if agent_id == routed_worker {
                    callback(event);
                } else {
                    routed_bridge.publish_query_event(
                        &routed_app,
                        &routed_parent,
                        &routed_generation,
                        agent_id,
                        event,
                    );
                }
            }),
        );
        let core_request = CoreAgentLaunchRequest {
            name: worker_id.clone(),
            agent_type: agent_definition.agent_type.clone(),
            agent_definition: Some(agent_definition.clone()),
            description: description.clone(),
            prompt: prompt.clone(),
            run_in_background: background,
            model: None,
            allowed_tools: agent_definition.tools.clone(),
            disallowed_tools: agent_definition.disallowed_tools.clone(),
            team_name: None,
            mode: agent_definition.permission_mode.clone(),
            isolation: agent_definition.isolation.clone(),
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
            fork_parent_is_non_interactive_session: Some(true),
            effort: None,
            fork_parent_thinking_config: None,
        };
        {
            let _io = poem_cli::session_agent_state::session_io_guard();
            if !poem_session::root_registry::generation_is_current(
                &worker_parent,
                &worker_generation,
            ) {
                return Err("stale worker launch".into());
            }
            self.upsert_ui_state(AgentUiUpdate {
                id: worker_id.clone(),
                name: role.clone(),
                role: role.clone(),
                status: "running".to_string(),
                current_task: Some(description.clone()),
                activity: t_with_params("gui.workerStarted", &[]),
                session_id: Some(worker_parent.clone()),
                output: None,
                error: None,
                backgrounded: background,
            });
            if empty_tools_whitelist {
                // Informational activity line only: status stays "running" and
                // `error` is intentionally left unset.
                if let Some(state) = self.ui_state.lock().get_mut(&worker_key) {
                    state.progress.push_activity(format!(
                        "WARNING: agent_type={} has an empty tools whitelist; this sub-agent has no tools. Set `tools: *` or omit `tools` in its definition.",
                        agent_definition.agent_type,
                    ));
                }
            }
        }
        let output = match runtime.launch_agent(&core_request) {
            Ok(output) => output,
            Err(error) => {
                if let Some(state) = self.ui_state.lock().get_mut(&worker_key) {
                    state.status = "failed".to_string();
                    state.error = Some(error.to_string());
                    state
                        .progress
                        .push_activity(format!("MCP/Agent failed: {}", error));
                }
                return Err(error.to_string());
            }
        };
        if !poem_session::root_registry::generation_is_current(&worker_parent, &worker_generation) {
            let _ =
                handles.cancel_agent(&AgentId::new(worker_id.clone()).map_err(|e| e.to_string())?);
            if let Some(state) = self.ui_state.lock().get_mut(&worker_key) {
                state.status = "failed".to_string();
                state.error = Some("parent session deleted while launching worker".to_string());
            }
            return Err("parent session deleted while launching worker".into());
        }
        self.runtime_handles_by_worker
            .lock()
            .insert(worker_key.clone(), handles);
        if !background {
            let output_status = output
                .output
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("completed");
            let output_error = output
                .output
                .get("error")
                .and_then(serde_json::Value::as_str)
                .map(ToString::to_string);
            // The runtime normally emits `status=failed`, but older/provider
            // paths may return a bare JSON result.  Keep the GUI truthful by
            // applying the same MCP contract used by the event callback:
            // required-MCP agents cannot complete without a real MCP call or
            // when a tool failure was observed.
            let mcp_call_count = mcp_tool_events.load(Ordering::Relaxed);
            let callback_error = self
                .ui_state
                .lock()
                .get(&worker_key)
                .and_then(|state| state.error.clone());
            let missing_mcp_call = requires_mcp && mcp_call_count == 0;
            let failed = output_status == "failed"
                || output_error.is_some()
                || callback_error.is_some()
                || missing_mcp_call;
            let final_error = output_error.or(callback_error).or_else(|| {
                missing_mcp_call.then(|| poem_i18n::t("gui.text.a22b3919210c").to_string())
            });
            if let Some(state) = self.ui_state.lock().get_mut(&worker_key) {
                state.status = if failed {
                    "failed".to_string()
                } else {
                    "completed".to_string()
                };
                state.output = Some(output.output.to_string());
                state.error = final_error;
            }
        }
        self.push_activity(
            &worker_key,
            output
                .output
                .get("status")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(output.progress_message.as_str()),
        );

        Ok(LaunchAgentResponse {
            agent_id: worker_id,
            description,
        })
    }

    /// Suspend a recoverable background worker in exactly one parent session.
    pub fn interrupt_worker_for_session(
        &self,
        worker_id: &str,
        parent: &str,
    ) -> Result<(), String> {
        self.hydrate_durable_sessions();
        let agent_id = AgentId::new(worker_id).map_err(|e| e.to_string())?;
        let handles = self
            .handles_for_agent_in_session(&agent_id, Some(parent))
            .ok_or("agent not found in parent session")?;
        poem_cli::agent_runtime::interrupt_agent_in_session(&handles, &agent_id)
    }

    pub fn resume_worker_for_session(
        &self,
        worker_id: &str,
        parent: &str,
        config: AppConfig,
        app: AppHandle,
    ) -> Result<(), String> {
        self.hydrate_durable_sessions();
        let agent_id = AgentId::new(worker_id).map_err(|e| e.to_string())?;
        let handles = self
            .handles_for_agent_in_session(&agent_id, Some(parent))
            .ok_or("agent not found in parent session")?;
        let workspace = self
            .gui_runtime
            .session_handler
            .workspace_for_session(parent)?;
        let root = self
            .gui_runtime
            .session_handler
            .storage_root_for_session(parent)?;
        let mut context = poem_gui_core::query::load_cli_context_for_gui_workspace(&workspace)
            .map_err(|e| e.to_string())?;
        context.session_agent_state = self.session_agent_state.clone();
        context.config.insert(
            "currentSessionId".into(),
            handles.session_id.as_str().into(),
        );
        context
            .config
            .insert("agentTranscriptParentSessionId".into(), parent.into());
        context.config.insert(
            "agentTranscriptSessionsRoot".into(),
            root.to_string_lossy().into_owned(),
        );
        apply_worker_api_config(&mut context, &config);
        context.mcp_runtime = self.gui_runtime.mcp_runtime_for_context(&context)?;
        context.mcp_server_manager = Some(self.gui_runtime.ide_mcp_server_manager.clone());
        let permission = crate::commands::core::gui_permission_callback(
            app.clone(),
            self.gui_runtime.clone(),
            parent.into(),
            workspace.to_string_lossy().into_owned(),
            config.permission_response_timeout_secs,
            context.runtime_config_overrides.clone(),
        );
        let permission_overrides = context.runtime_config_overrides.clone();
        poem_gui_core::query::install_gui_permission_resolvers_with_overrides(
            &mut context,
            &self.gui_runtime,
            &SessionId::new(parent).map_err(|e| e.to_string())?,
            Some(permission),
            permission_overrides,
        );
        let bridge = self.clone_for_callback();
        let owner = parent.to_string();
        let epoch = handles.generation.clone();
        context.agent_event_callback = Some(Arc::new(move |agent, event| {
            bridge.publish_query_event(&app, &owner, &epoch, agent, event)
        }));
        poem_cli::agent_runtime::resume_agent_in_session(Arc::new(context), &handles, &agent_id)
    }

    pub async fn continue_worker(&self, worker_id: String, message: String) -> Result<(), String> {
        self.continue_worker_for_session(worker_id, message, None)
            .await
    }

    /// Queue a follow-up for a durable worker without relaunch capability.
    /// A Completed worker is rejected here; the GUI path reopens it via
    /// `continue_worker_for_session_with_relaunch`.
    pub async fn continue_worker_for_session(
        &self,
        worker_id: String,
        message: String,
        parent_session_id: Option<&str>,
    ) -> Result<(), String> {
        self.continue_worker_inner(worker_id, message, parent_session_id, None, None, None)
    }

    /// GUI follow-up path. A Completed worker is reopened, the message is queued,
    /// and the worker is relaunched through the same resume path used by
    /// `resume_worker_for_session`. The config is resolved by the caller; a failure
    /// is reported before any state is changed.
    pub fn continue_worker_for_session_with_relaunch(
        &self,
        worker_id: String,
        message: String,
        parent_session_id: Option<&str>,
        config: Result<AppConfig, String>,
        app: AppHandle,
        model: Option<String>,
        profile_id: Option<String>,
    ) -> Result<(), String> {
        self.continue_worker_inner(
            worker_id,
            message,
            parent_session_id,
            Some((config, app)),
            model,
            profile_id,
        )
    }

    fn continue_worker_inner(
        &self,
        worker_id: String,
        message: String,
        parent_session_id: Option<&str>,
        relaunch: Option<(Result<AppConfig, String>, AppHandle)>,
        model: Option<String>,
        profile_id: Option<String>,
    ) -> Result<(), String> {
        validate_subagent_message(&message)?;
        let model = model
            .as_deref()
            .map(poem_cli::agent_runtime::validate_agent_model_override)
            .transpose()?;
        let profile_id = profile_id
            .map(|selector| {
                if selector.is_empty() {
                    return Ok::<String, String>(String::new());
                }
                let profiles = poem_config::api_profiles::load_agent_api_profiles()?;
                let profile =
                    poem_config::api_profiles::resolve_agent_api_profile(&profiles, &selector)?;
                if profile
                    .api_for_model(model.as_deref())
                    .model
                    .as_deref()
                    .is_none_or(|model| model.trim().is_empty())
                {
                    return Err("所选供应商没有默认模型，请为子 Agent 指定模型".into());
                }
                Ok(profile.id.clone())
            })
            .transpose()?;
        let agent_id = AgentId::new(worker_id.clone()).map_err(|e| e.to_string())?;
        let handles = self
            .handles_for_agent_in_session(&agent_id, parent_session_id)
            .ok_or_else(|| t_with_params("gui.agentNotFoundInRuntimeCannotContinue", &[]))?;
        let reopened = {
            let _io = poem_cli::session_agent_state::session_io_guard();
            if !handles.is_current() {
                return Err("stale session generation".into());
            }
            let state = handles
                .control_plane
                .snapshot(&agent_id)
                .map_err(|error| error.to_string())?
                .state;
            let reopen = match state {
                poem_agent::ControlAgentState::Completed => {
                    let Some((config, app)) = relaunch else {
                        return Err(
                            "agent has completed; follow-up messages can only reopen it from the GUI"
                                .into(),
                        );
                    };
                    Some((config?, app))
                }
                other if other.is_terminal() => {
                    return Err(format!(
                        "agent is {other:?} and cannot accept follow-up messages; only completed agents can be reopened"
                    ));
                }
                _ => None,
            };
            let queue = || {
                handles
                    .control_plane
                    .queue_pending(
                        format!(
                            "gui-continue:{}:{}",
                            agent_id.as_str(),
                            uuid::Uuid::new_v4()
                        ),
                        format!("gui-message:{}", uuid::Uuid::new_v4()),
                        &agent_id,
                        message,
                    )
                    .map_err(|e| e.to_string())
            };
            let changed = model.is_some() || profile_id.is_some();
            let previous =
                poem_cli::agent_runtime::agent_api_selection_in_session(&handles, &agent_id)?;
            if changed {
                let mut selection = previous.clone();
                if profile_id.is_some() {
                    selection.profile_id = profile_id;
                    selection.model = None;
                }
                if model.is_some() {
                    selection.model = model;
                }
                poem_cli::agent_runtime::set_agent_api_selection_in_session(
                    &handles, &agent_id, &selection,
                )?;
            }
            let queued = if reopen.is_some() {
                poem_cli::agent_runtime::reopen_completed_agent_and_queue_in_session(
                    &handles, &agent_id, queue,
                )
            } else {
                queue()
            };
            if let Err(error) = queued {
                if changed {
                    poem_cli::agent_runtime::set_agent_api_selection_in_session(
                        &handles, &agent_id, &previous,
                    )?;
                }
                return Err(error);
            }
            self.push_activity(
                &agent_key(
                    parent_session_id.unwrap_or(handles.session_id.as_str()),
                    &worker_id,
                ),
                &t_with_params("gui.receivedContinueMessage", &[]),
            );
            reopen
        };
        if let Some((config, app)) = reopened {
            // Released the session IO guard above: the resume path acquires it.
            self.resume_worker_for_session(
                &worker_id,
                parent_session_id.unwrap_or(handles.session_id.as_str()),
                config,
                app,
            )?;
        }
        Ok(())
    }

    pub async fn stop_worker(&self, worker_id: String) -> Result<(), String> {
        self.stop_worker_for_session(worker_id, None).await
    }

    pub async fn stop_worker_for_session(
        &self,
        worker_id: String,
        parent_session_id: Option<&str>,
    ) -> Result<(), String> {
        let agent_id = AgentId::new(worker_id.clone()).map_err(|e| e.to_string())?;
        let handles = self
            .handles_for_agent_in_session(&agent_id, parent_session_id)
            .ok_or_else(|| t_with_params("gui.agentNotFoundInRuntimeCannotStop", &[]))?;
        handles.cancel_agent(&agent_id)?;
        self.push_activity(
            &agent_key(
                parent_session_id.unwrap_or(handles.session_id.as_str()),
                &worker_id,
            ),
            &t_with_params("gui.stopRequested", &[]),
        );
        Ok(())
    }

    fn handles_for_agent(&self, agent_id: &AgentId) -> Option<SessionAgentHandles> {
        self.handles_for_agent_in_session(agent_id, None)
    }

    fn handles_for_agent_in_session(
        &self,
        agent_id: &AgentId,
        parent_session_id: Option<&str>,
    ) -> Option<SessionAgentHandles> {
        let matches_session = |handles: &SessionAgentHandles| {
            parent_session_id.is_none_or(|parent| {
                handles.session_id.as_str() == parent
                    || poem_cli::subagent_transcript::owner_for_task_snapshot(
                        &handles.task_snapshot_path(),
                    )
                    .as_deref()
                        == Some(parent)
            })
        };
        let mut matches = self
            .session_agent_state
            .all_session_handles()
            .into_iter()
            .filter_map(|(_, handles)| {
                if !handles.is_current() || !matches_session(&handles) {
                    return None;
                }
                let contains = handles
                    .orchestrator
                    .lock()
                    .map(|orchestrator| orchestrator.get(agent_id).is_some())
                    .unwrap_or(false);
                contains.then_some(handles)
            });
        let first = matches.next();
        if matches.next().is_some() {
            None
        } else {
            first
        }
    }

    pub async fn snapshot(&self) -> GuiAgentSnapshot {
        let statuses = self.statuses(true).await;
        GuiAgentSnapshot {
            total_workers: statuses.len() as u32,
            active_workers: statuses
                .iter()
                .filter(|status| is_agent_active_status(&status.status))
                .count() as u32,
            completed_tasks: statuses
                .iter()
                .filter(|status| status.status == "completed")
                .count() as u32,
            failed_tasks: statuses
                .iter()
                .filter(|status| status.status == "failed")
                .count() as u32,
        }
    }

    pub async fn statuses(&self, include_inactive: bool) -> Vec<GuiAgentStatus> {
        // 新的 GUI 进程以空的内存注册表启动。在投影状态之前，
        // 重新附加持久化会话元数据引用的每个持久监督器，
        // 否则历史子代理将从树中消失，直到另一个查询恰好重新创建其句柄。
        self.hydrate_durable_sessions();
        let ui_state = self.ui_state.lock().clone();
        self.prune_terminal_live_events(&ui_state);
        let mut runtime_handles = self.session_agent_state.all_session_handles();
        runtime_handles.extend(
            self.runtime_handles_by_worker
                .lock()
                .values()
                .cloned()
                .map(|handles| (handles.session_id.as_str().to_string(), handles)),
        );

        let mut output: BTreeMap<String, GuiAgentStatus> = BTreeMap::new();
        for ui in ui_state.values() {
            let id = &ui.id;
            if ui
                .session_id
                .as_deref()
                .is_some_and(poem_session::root_registry::is_deleted)
            {
                continue;
            }
            if !include_inactive && !is_agent_active_status(&ui.status) {
                continue;
            }
            output.insert(
                format!("{}:{}", ui.session_id.as_deref().unwrap_or_default(), id),
                GuiAgentStatus {
                    id: id.clone(),
                    name: ui.name.clone(),
                    status: ui.status.clone(),
                    current_task: ui.current_task.clone(),
                    progress: Some(GuiAgentProgress {
                        tool_use_count: ui.progress.tool_use_count,
                        token_count: ui.progress.token_count,
                        last_activity: ui.progress.last_activity.clone(),
                        recent_activities: ui.progress.recent_activities.clone(),
                    }),
                    started_at: Some(ui.started_at),
                    role: Some(ui.role.clone()),
                    output: ui.output.clone(),
                    error: ui.error.clone(),
                    unread_count: 0,
                    pending_messages: 0,
                    backgrounded: ui.backgrounded,
                    session_id: ui.session_id.clone(),
                },
            );
        }
        for (runtime_session_id, handles) in runtime_handles {
            let owner_session_id = poem_cli::subagent_transcript::owner_for_task_snapshot(
                &handles.task_snapshot_path(),
            )
            .unwrap_or(runtime_session_id);
            if poem_session::root_registry::is_deleted(&owner_session_id) {
                continue;
            }
            let team = handles
                .orchestrator
                .lock()
                .map(|orchestrator| orchestrator.team())
                .unwrap_or_default();
            for run in team {
                if !include_inactive && !run.is_running() {
                    continue;
                }
                let id = run.spec.id.as_str().to_string();
                let ui = ui_state
                    .get(&agent_key(&owner_session_id, &id))
                    .filter(|state| state.session_id.as_deref() == Some(owner_session_id.as_str()));
                let status = if run.is_running()
                    && self
                        .recovered_sessions
                        .lock()
                        .contains(handles.session_id.as_str())
                    && !handles.recovery_started.load(Ordering::Acquire)
                    && !handles.has_live_agent(&run.spec.id)
                {
                    "interrupted".to_string()
                } else {
                    run.status.as_legacy_str().to_string()
                };
                if !include_inactive && !is_agent_active_status(&status) {
                    continue;
                }
                output.insert(
                    format!("{}:{}", owner_session_id, id),
                    GuiAgentStatus {
                        id: id.clone(),
                        name: ui.map(|s| s.name.clone()).unwrap_or_else(|| id.clone()),
                        status,
                        current_task: ui
                            .and_then(|s| s.current_task.clone())
                            .or_else(|| Some(run.spec.prompt.clone())),
                        progress: ui.map(|s| GuiAgentProgress {
                            tool_use_count: s.progress.tool_use_count,
                            token_count: s.progress.token_count,
                            last_activity: s.progress.last_activity.clone(),
                            recent_activities: s.progress.recent_activities.clone(),
                        }),
                        started_at: run
                            .started_at_ms
                            .map(|v| v as i64)
                            .or_else(|| ui.map(|s| s.started_at)),
                        role: Some(run.spec.role.clone()),
                        output: (!run.output.is_empty())
                            .then_some(run.output.clone())
                            .or_else(|| ui.and_then(|s| s.output.clone())),
                        error: run
                            .error
                            .clone()
                            .or_else(|| ui.and_then(|s| s.error.clone())),
                        unread_count: run.unread_count(),
                        pending_messages: run.pending_messages.len(),
                        backgrounded: run.is_backgrounded(),
                        session_id: ui.and_then(|s| s.session_id.clone()).or_else(|| {
                            (!owner_session_id.is_empty()).then_some(owner_session_id.clone())
                        }),
                    },
                );
            }
        }
        let mut output = output.into_values().collect::<Vec<_>>();
        output.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        output
    }

    fn hydrate_durable_sessions(&self) {
        let mut last = self.last_discovery.lock();
        if last.is_some_and(|instant| instant.elapsed() < std::time::Duration::from_secs(30)) {
            return;
        }
        *last = Some(std::time::Instant::now());
        drop(last);
        let mut visited = std::collections::HashSet::new();
        // 只需要 id 和工作目录：用摘要列表，签名未变的会话不会被读取或解析。
        for session in self
            .gui_runtime
            .session_handler
            .list_summaries_across_workspaces()
        {
            let root = match self
                .gui_runtime
                .session_handler
                .storage_root_for_summary(&session)
            {
                Ok(root) => root,
                Err(error) => {
                    eprintln!("[gui-agent] cannot resolve session {}: {error}", session.id);
                    continue;
                }
            };
            if !visited.insert(root.clone()) {
                continue;
            }
            if let Err(error) = self.hydrate_storage_root(root) {
                eprintln!(
                    "[gui-agent] failed to hydrate durable session {}: {}",
                    session.id, error
                );
            }
        }
    }

    #[cfg(test)]
    fn hydrate_workspace(&self, workspace: PathBuf) -> Result<(), poem_cli::CliError> {
        self.hydrate_storage_root(
            poem_config::cache_migration::workspace_state_directory(&workspace).join("sessions"),
        )
    }
    fn hydrate_storage_root(&self, root: PathBuf) -> Result<(), poem_cli::CliError> {
        let mut context = poem_cli::CliContext::snapshot();
        // Replay into the exact registry used by status projection and worker commands.
        context.session_agent_state = self.session_agent_state.clone();
        let before = self
            .session_agent_state
            .all_session_handles()
            .into_iter()
            .map(|(id, _)| id)
            .collect::<std::collections::HashSet<_>>();
        let result = poem_cli::agents::hydrate_durable_agent_sessions_at_root(&context, &root);
        self.recovered_sessions.lock().extend(
            self.session_agent_state
                .all_session_handles()
                .into_iter()
                .map(|(id, _)| id)
                .filter(|id| !before.contains(id)),
        );
        result
    }

    fn upsert_ui_state(&self, update: AgentUiUpdate) {
        if update
            .session_id
            .as_deref()
            .is_some_and(poem_session::root_registry::is_deleted)
        {
            return;
        }
        let mut states = self.ui_state.lock();
        states.insert(
            agent_key(update.session_id.as_deref().unwrap_or_default(), &update.id),
            AgentUiState {
                id: update.id,
                name: update.name,
                role: update.role,
                status: update.status,
                current_task: update.current_task,
                started_at: chrono::Utc::now().timestamp_millis(),
                progress: AgentProgressState::new(update.activity),
                session_id: update.session_id,
                output: update.output,
                error: update.error,
                backgrounded: update.backgrounded,
            },
        );
    }

    /// Bounds `live_events` growth: once more than `MAX_LIVE_EVENT_AGENTS` agents
    /// are buffered, evict the oldest (by `started_at`) whose ui_state is terminal.
    /// Agents without a ui_state entry, or still active, are never evicted.
    /// Takes only the `live_events` lock; `ui_state` is passed in as a snapshot.
    fn prune_terminal_live_events(&self, ui_state: &BTreeMap<String, AgentUiState>) {
        let mut buffers = self.live_events.lock();
        if buffers.len() <= MAX_LIVE_EVENT_AGENTS {
            return;
        }
        let excess = buffers.len() - MAX_LIVE_EVENT_AGENTS;
        let mut candidates = buffers
            .keys()
            .filter_map(|key| {
                let state = ui_state.get(key)?;
                is_terminal_agent_status(&state.status).then(|| (state.started_at, key.clone()))
            })
            .collect::<Vec<_>>();
        candidates.sort();
        for (_, key) in candidates.into_iter().take(excess) {
            buffers.remove(&key);
        }
    }

    fn push_activity(&self, id: &str, activity: &str) {
        let mut states = self.ui_state.lock();
        let key = if states.contains_key(id) {
            Some(id.to_string())
        } else {
            let mut keys = states
                .iter()
                .filter(|(_, state)| state.id == id)
                .map(|(key, _)| key.clone());
            let first = keys.next();
            if keys.next().is_some() { None } else { first }
        };
        if let Some(state) = key.and_then(|key| states.get_mut(&key)) {
            state.progress.push_activity(activity);
        }
    }
}

struct AgentUiUpdate {
    id: String,
    name: String,
    role: String,
    status: String,
    current_task: Option<String>,
    activity: String,
    session_id: Option<String>,
    output: Option<String>,
    error: Option<String>,
    backgrounded: bool,
}

fn session_task_output_root(working_dir: &std::path::Path, session_id: &SessionId) -> PathBuf {
    poem_cli::runtime::compatible_agent_tasks_root(working_dir, session_id)
}

fn apply_worker_api_config(context: &mut poem_cli::CliContext, config: &AppConfig) {
    let api = &mut context.runtime_config.project.api;
    api.api_key = Some(config.api_key.clone());
    api.base_url = Some(config.base_url.clone());
    api.provider = Some(config.provider.clone());
    api.model = Some(config.model.clone());
    api.max_tokens = Some(config.max_tokens);
    api.temperature = config.temperature;
    api.top_p = config.top_p;
    api.timeout_ms = config.timeout_ms;
    api.retry_count = config.retry_count;
    api.retry_interval_ms = config.retry_interval_ms;
    api.proxy_url = config.proxy_url.clone();
    api.input_price_per_million = config.input_price_per_million;
    api.output_price_per_million = config.output_price_per_million;
    context.runtime_config_overrides.api_key = api.api_key.clone();
    context.runtime_config_overrides.base_url = api.base_url.clone();
    context.runtime_config_overrides.provider = api.provider.clone();
    context.runtime_config_overrides.model = api.model.clone();
}

fn runtime_agent_definition(
    config: &AppConfig,
    role: &str,
) -> Result<poem_agent::AgentDefinition, String> {
    let definitions = crate::commands::agent::try_runtime_agent_definitions(config)?;
    definitions
        .iter()
        .find(|definition| {
            definition.agent_type == role
                || crate::commands::config::localized_runtime_agent_name(&definition.agent_type)
                    == role
        })
        .cloned()
        .ok_or_else(|| {
            let available = definitions
                .iter()
                .map(|definition| definition.agent_type.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            if available.is_empty() {
                t_with_params("gui.noTuiCliRuntimeAgentDefinitions", &[])
            } else {
                t_with_params(
                    "gui.agentTypeNotFound",
                    &[("role", &role), ("available", &available)],
                )
            }
        })
}

impl Default for GuiAgentBridge {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_agent::{AgentSpec, AgentStatus};

    fn recoverable_worker(handles: &SessionAgentHandles, id: &AgentId) {
        handles
            .control_plane
            .launch(
                "launch",
                None,
                AgentSpec {
                    id: id.clone(),
                    role: "general-purpose".into(),
                    prompt: "review".into(),
                    background: true,
                    capabilities: Vec::new(),
                    subscriptions: Vec::new(),
                    max_runtime_secs: None,
                    max_message_rounds: None,
                },
            )
            .unwrap();
        let request: CoreAgentLaunchRequest = serde_json::from_value(serde_json::json!({
            "name": id.as_str(), "agent_type":"general-purpose",
            "agent_definition":runtime_agent_definition(&AppConfig::default(), "general-purpose").unwrap(),
            "description":"review", "prompt":"review", "run_in_background":true,
            "is_fork":false, "use_exact_tools":false, "inherits_model":false,
            "fork_context_messages":[], "fork_prompt_messages":[], "fork_exact_tool_names":[]
        })).unwrap();
        let task = poem_task::TaskId::new(id.as_str()).unwrap();
        let mut tasks = handles.task_manager.lock().unwrap();
        tasks
            .create_local_agent_for_lifecycle(task.clone(), "review", "review", true, true)
            .unwrap();
        tasks
            .set_metadata(
                &task,
                "agentLaunchRequest",
                serde_json::to_value(request).unwrap(),
            )
            .unwrap();
    }

    #[tokio::test]
    async fn host_interrupt_scopes_same_named_workers_and_queues_without_resuming() {
        let root =
            std::env::temp_dir().join(format!("poem-gui-interrupt-{}", uuid::Uuid::new_v4()));
        let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
        let bridge = GuiAgentBridge::with_session_agent_state(registry.clone());
        let id = AgentId::new("reviewer").unwrap();
        let mut handles = Vec::new();
        for parent in ["interrupt-parent-one", "interrupt-parent-two"] {
            let h = registry
                .handles_for_session(
                    &SessionId::new(parent).unwrap(),
                    root.join(parent).join("tasks"),
                )
                .unwrap();
            recoverable_worker(&h, &id);
            handles.push(h);
        }
        assert!(
            bridge
                .interrupt_worker_for_session(id.as_str(), "missing-parent")
                .is_err()
        );
        assert_eq!(
            handles[1].control_plane.snapshot(&id).unwrap().state,
            poem_agent::ControlAgentState::Running
        );
        bridge
            .interrupt_worker_for_session(id.as_str(), "interrupt-parent-two")
            .unwrap();
        assert_eq!(
            handles[0].control_plane.snapshot(&id).unwrap().state,
            poem_agent::ControlAgentState::Running
        );
        assert_eq!(
            handles[1].control_plane.snapshot(&id).unwrap().state,
            poem_agent::ControlAgentState::Suspended
        );
        // Repeated host requests are safe; sending while paused never resumes execution.
        bridge
            .interrupt_worker_for_session(id.as_str(), "interrupt-parent-two")
            .unwrap();
        bridge
            .continue_worker_for_session(
                id.as_str().into(),
                "queued only".into(),
                Some("interrupt-parent-two"),
            )
            .await
            .unwrap();
        assert_eq!(
            handles[1].control_plane.snapshot(&id).unwrap().state,
            poem_agent::ControlAgentState::Suspended
        );
        assert_eq!(
            handles[1]
                .orchestrator
                .lock()
                .unwrap()
                .pending_message_count(&id)
                .unwrap(),
            1
        );
        assert_eq!(
            handles[0]
                .orchestrator
                .lock()
                .unwrap()
                .pending_message_count(&id)
                .unwrap(),
            0
        );
        assert!(
            handles[1]
                .control_plane
                .lease_next_pending("must-stay-queued", &id)
                .unwrap()
                .is_none()
        );
        assert!(
            bridge
                .statuses(false)
                .await
                .iter()
                .any(|s| s.id == "reviewer"
                    && s.session_id.as_deref() == Some("interrupt-parent-two")
                    && s.status == "waiting_for_message")
        );
        handles[1].cancel_agent(&id).unwrap();
        // A late pause is a harmless no-op after permanent stop; it cannot revive it.
        bridge
            .interrupt_worker_for_session(id.as_str(), "interrupt-parent-two")
            .unwrap();
        assert_eq!(
            handles[1].control_plane.snapshot(&id).unwrap().state,
            poem_agent::ControlAgentState::Cancelled
        );
        drop(handles);
        drop(bridge);
        drop(registry);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn host_interrupt_rejects_incomplete_foreground_and_mismatched_launch_metadata() {
        let root = std::env::temp_dir().join(format!(
            "poem-gui-control-metadata-{}",
            uuid::Uuid::new_v4()
        ));
        let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
        let bridge = GuiAgentBridge::with_session_agent_state(registry.clone());
        let parent = "control-metadata-parent";
        let handles = registry
            .handles_for_session(&SessionId::new(parent).unwrap(), root.join("tasks"))
            .unwrap();
        let id = AgentId::new("reviewer").unwrap();
        recoverable_worker(&handles, &id);
        let task = poem_task::TaskId::new(id.as_str()).unwrap();
        let original = handles
            .task_manager
            .lock()
            .unwrap()
            .get(&task)
            .unwrap()
            .metadata["agentLaunchRequest"]
            .clone();
        let journal = std::fs::read(handles.supervisor.journal_path()).unwrap();
        for (field, value) in [
            ("run_in_background", serde_json::json!(false)),
            ("agent_definition", serde_json::Value::Null),
            ("name", serde_json::json!("some-other-agent")),
        ] {
            let mut request = original.clone();
            request[field] = value;
            handles
                .task_manager
                .lock()
                .unwrap()
                .set_metadata(&task, "agentLaunchRequest", request)
                .unwrap();
            assert!(
                bridge
                    .interrupt_worker_for_session(id.as_str(), parent)
                    .is_err(),
                "must reject {field}"
            );
            assert_eq!(
                handles.control_plane.snapshot(&id).unwrap().state,
                poem_agent::ControlAgentState::Running
            );
            assert_eq!(
                std::fs::read(handles.supervisor.journal_path()).unwrap(),
                journal
            );
        }
        drop(handles);
        drop(bridge);
        drop(registry);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn host_followup_rejects_oversized_utf8_byte_lengths_before_queueing() {
        let root =
            std::env::temp_dir().join(format!("poem-gui-message-bound-{}", uuid::Uuid::new_v4()));
        let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
        let bridge = GuiAgentBridge::with_session_agent_state(registry.clone());
        let parent = "message-bound-parent";
        let handles = registry
            .handles_for_session(&SessionId::new(parent).unwrap(), root.join("tasks"))
            .unwrap();
        let id = AgentId::new("reviewer").unwrap();
        recoverable_worker(&handles, &id);
        for message in [
            " \n\t".into(),
            "a".repeat(SUBAGENT_MESSAGE_MAX + 1),
            "中".repeat(SUBAGENT_MESSAGE_MAX / 3 + 1),
        ] {
            assert!(
                bridge
                    .continue_worker_for_session(id.as_str().into(), message, Some(parent))
                    .await
                    .is_err()
            );
        }
        assert_eq!(
            handles
                .orchestrator
                .lock()
                .unwrap()
                .pending_message_count(&id)
                .unwrap(),
            0
        );
        bridge
            .continue_worker_for_session(
                id.as_str().into(),
                "a".repeat(SUBAGENT_MESSAGE_MAX),
                Some(parent),
            )
            .await
            .unwrap();
        assert_eq!(
            handles
                .orchestrator
                .lock()
                .unwrap()
                .pending_message_count(&id)
                .unwrap(),
            1
        );
        drop(handles);
        drop(bridge);
        drop(registry);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn completed_workers_survive_a_fresh_bridge_and_registry() {
        let root = std::env::temp_dir().join(format!("poem-gui-restart-{}", uuid::Uuid::new_v4()));
        let id = AgentId::new("workspace-reader").unwrap();
        {
            let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
            for parent in ["restart-parent-a", "restart-parent-b"] {
                let handles = registry
                    .handles_for_session(
                        &SessionId::new(parent).unwrap(),
                        poem_config::cache_migration::workspace_state_directory(&root)
                            .join("sessions")
                            .join(parent)
                            .join("tasks"),
                    )
                    .unwrap();
                handles
                    .control_plane
                    .launch(
                        format!("launch-{parent}"),
                        None,
                        AgentSpec {
                            id: id.clone(),
                            role: "general-purpose".into(),
                            prompt: parent.into(),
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
                    .complete(
                        format!("complete-{parent}"),
                        &id,
                        Some(format!("done-{parent}")),
                    )
                    .unwrap();
            }
        }
        let mut runtime = poem_gui_core::GuiRuntime::new(Some(root.display().to_string()));
        runtime.session_handler = Arc::new(poem_gui_core::SessionHandler::new(
            root.join("gui-sessions"),
        ));
        runtime.session_handler.set_poemai_working_directory(&root);
        let mut parent = runtime
            .session_handler
            .create_session(
                Some("restart parent".into()),
                Some(root.display().to_string()),
            )
            .unwrap();
        parent.id = "restart-parent-a".into();
        runtime
            .session_handler
            .save_session_checked(&parent)
            .unwrap();
        let bridge = GuiAgentBridge::with_runtime(Arc::new(runtime));
        assert!(bridge.session_agent_state.all_session_handles().is_empty());
        // Exercise the public status path, just as the sidebar does after restarting.
        assert!(
            bridge
                .statuses(true)
                .await
                .iter()
                .any(|status| status.id == id.as_str()
                    && status.session_id.as_deref() == Some("restart-parent-a"))
        );
        bridge.hydrate_workspace(root.clone()).unwrap();
        bridge.hydrate_workspace(root.clone()).unwrap();
        assert!(bridge.session_agent_state.all_session_handles().len() >= 2);
        let statuses = bridge.statuses(true).await;
        for parent in ["restart-parent-a", "restart-parent-b"] {
            let status = statuses
                .iter()
                .find(|status| {
                    status.id == id.as_str() && status.session_id.as_deref() == Some(parent)
                })
                .unwrap();
            assert_eq!(status.status, "completed");
            assert_eq!(
                status.output.as_deref(),
                Some(format!("done-{parent}").as_str())
            );
            assert_eq!(status.current_task.as_deref(), Some(parent));
        }
        drop(bridge);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn identical_worker_names_are_listed_and_messaged_in_the_correct_parent_session() {
        let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
        let bridge = GuiAgentBridge::with_session_agent_state(registry.clone());
        let root =
            std::env::temp_dir().join(format!("poem-gui-agent-scope-{}", uuid::Uuid::new_v4()));
        let id = AgentId::new("reviewer").unwrap();
        let mut all = Vec::new();
        for session in ["parent-one", "parent-two"] {
            let handles = registry
                .handles_for_session(
                    &SessionId::new(session).unwrap(),
                    root.join(session).join("tasks"),
                )
                .unwrap();
            handles
                .control_plane
                .launch(
                    format!("launch-{session}"),
                    None,
                    AgentSpec {
                        id: id.clone(),
                        role: "reviewer".into(),
                        prompt: "review".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
            all.push(handles);
        }
        assert_eq!(
            bridge
                .statuses(true)
                .await
                .iter()
                .filter(|worker| worker.id == "reviewer")
                .count(),
            2
        );
        assert!(
            bridge
                .continue_worker("reviewer".into(), "ambiguous".into())
                .await
                .is_err()
        );
        assert!(bridge.stop_worker("reviewer".into()).await.is_err());
        bridge
            .continue_worker_for_session(
                "reviewer".into(),
                "only second".into(),
                Some("parent-two"),
            )
            .await
            .unwrap();
        assert_eq!(
            all[0]
                .orchestrator
                .lock()
                .unwrap()
                .pending_message_count(&id)
                .unwrap(),
            0
        );
        assert_eq!(
            all[1]
                .orchestrator
                .lock()
                .unwrap()
                .pending_message_count(&id)
                .unwrap(),
            1
        );
        assert!(
            bridge
                .continue_worker_for_session(
                    "reviewer".into(),
                    "wrong session".into(),
                    Some("missing-parent")
                )
                .await
                .is_err()
        );
        drop(all);
        drop(bridge);
        drop(registry);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn recovered_unfinished_worker_is_interrupted_until_executor_recovery() {
        let root = std::env::temp_dir().join(format!("poem-interrupted-{}", uuid::Uuid::new_v4()));
        let parent = SessionId::new(format!("parent-{}", uuid::Uuid::new_v4())).unwrap();
        let id = AgentId::new("unfinished").unwrap();
        {
            let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
            let handles = registry
                .handles_for_session(
                    &parent,
                    poem_config::cache_migration::workspace_state_directory(&root)
                        .join("sessions")
                        .join(parent.as_str())
                        .join("tasks"),
                )
                .unwrap();
            handles
                .control_plane
                .launch(
                    "launch",
                    None,
                    AgentSpec {
                        id: id.clone(),
                        role: "general-purpose".into(),
                        prompt: "unfinished".into(),
                        background: true,
                        capabilities: Vec::new(),
                        subscriptions: Vec::new(),
                        max_runtime_secs: None,
                        max_message_rounds: None,
                    },
                )
                .unwrap();
        }
        let bridge = GuiAgentBridge::new();
        bridge.hydrate_workspace(root.clone()).unwrap();
        let statuses = bridge.statuses(true).await;
        assert_eq!(
            statuses
                .iter()
                .find(|status| status.session_id.as_deref() == Some(parent.as_str()))
                .unwrap()
                .status,
            "interrupted"
        );
        assert!(
            !bridge
                .statuses(false)
                .await
                .iter()
                .any(|status| status.session_id.as_deref() == Some(parent.as_str()))
        );
        drop(bridge);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn live_event_buffers_reject_ambiguous_unscoped_identity() {
        let bridge = GuiAgentBridge::new();
        bridge.live_events.lock().insert(
            agent_key("a", "reader"),
            vec![serde_json::json!({"text":"a"})],
        );
        bridge.live_events.lock().insert(
            agent_key("b", "reader"),
            vec![serde_json::json!({"text":"b"})],
        );
        assert!(bridge.live_events("reader", None).is_err());
        assert_eq!(
            bridge.live_events("reader", Some("b")).unwrap()[0]["text"],
            "b"
        );
        bridge.forget_session("a");
        assert_eq!(bridge.live_events("reader", None).unwrap()[0]["text"], "b");
    }

    fn fixture_ui_state(id: &str, status: &str, started_at: i64) -> AgentUiState {
        AgentUiState {
            id: id.into(),
            name: id.into(),
            role: "general-purpose".into(),
            status: status.into(),
            current_task: None,
            started_at,
            progress: AgentProgressState::new("fixture"),
            session_id: Some("fixture-parent".into()),
            output: None,
            error: None,
            backgrounded: true,
        }
    }

    #[test]
    fn worker_finished_promotes_only_running_state() {
        let mut running = fixture_ui_state("w", "running", 1);
        apply_worker_query_finished(&mut running);
        assert_eq!(running.status, "completed");
        assert_eq!(running.progress.last_activity, "子 Agent 已完成");

        for terminal in ["failed", "stopped", "cancelled", "completed"] {
            let mut state = fixture_ui_state("w", terminal, 1);
            apply_worker_query_finished(&mut state);
            assert_eq!(state.status, terminal);
        }
    }

    #[test]
    fn worker_cleanup_keeps_active_agents_and_evicts_oldest_terminal() {
        let bridge = GuiAgentBridge::new();
        let mut ui = BTreeMap::new();
        for i in 0..70 {
            let id = format!("w{i}");
            let key = agent_key("p", &id);
            // The first 10 agents are still running; the rest are completed.
            let status = if i < 10 { "running" } else { "completed" };
            ui.insert(key.clone(), fixture_ui_state(&id, status, i as i64));
            bridge
                .live_events
                .lock()
                .insert(key, vec![serde_json::json!({"i": i})]);
        }
        // An entry with no ui_state is never evicted.
        bridge
            .live_events
            .lock()
            .insert(agent_key("p", "orphan"), Vec::new());

        bridge.prune_terminal_live_events(&ui);

        let buffers = bridge.live_events.lock();
        // 71 buffers (70 agents + orphan) trimmed to the cap of 64: 7 evicted.
        assert_eq!(buffers.len(), MAX_LIVE_EVENT_AGENTS);
        assert!(buffers.contains_key(&agent_key("p", "orphan")));
        for i in 0..10 {
            assert!(buffers.contains_key(&agent_key("p", &format!("w{i}"))));
        }
        // Oldest completed agents (started_at 10..=16) are the ones evicted.
        for i in 10..17 {
            assert!(!buffers.contains_key(&agent_key("p", &format!("w{i}"))));
        }
        assert!(buffers.contains_key(&agent_key("p", "w17")));
    }

    #[test]
    fn worker_api_uses_the_supplied_gui_request_configuration() {
        let mut context = poem_cli::CliContext::snapshot();
        let config = AppConfig {
            api_key: "fixture-only".into(),
            base_url: "http://127.0.0.1:9999".into(),
            provider: "openai".into(),
            model: "selected-model".into(),
            timeout_ms: Some(15000),
            retry_count: Some(0),
            max_tokens: 1234,
            ..AppConfig::default()
        };
        apply_worker_api_config(&mut context, &config);
        assert_eq!(
            context.runtime_config.project.api.base_url,
            Some(config.base_url)
        );
        assert_eq!(context.runtime_config.project.api.model, Some(config.model));
        assert_eq!(context.runtime_config.project.api.max_tokens, Some(1234));
        assert_eq!(
            context.runtime_config_overrides.api_key.as_deref(),
            Some("fixture-only")
        );
    }

    #[tokio::test]
    async fn shared_runtime_agent_is_visible_and_controllable_without_private_worker_map() {
        let registry = poem_cli::session_agent_state::SessionAgentStateRegistry::default();
        let bridge = GuiAgentBridge::with_session_agent_state(registry.clone());
        let session_id = SessionId::new("gui-shared-agent-session").unwrap();
        let handles = registry
            .handles_for_session(
                &session_id,
                std::env::temp_dir()
                    .join(format!("poem-gui-shared-agent-{}", uuid::Uuid::new_v4())),
            )
            .unwrap();
        let agent_id = AgentId::new("model-launched-agent").unwrap();
        handles
            .supervisor
            .commit("gui-shared-agent:create", "fork", |orchestrator| {
                orchestrator.fork(
                    AgentSpec {
                        id: agent_id.clone(),
                        role: "reviewer".to_string(),
                        prompt: "review shared runtime".to_string(),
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
            .unwrap();

        let statuses = bridge.statuses(false).await;
        let status = statuses
            .iter()
            .find(|status| status.id == agent_id.as_str())
            .unwrap();
        assert_eq!(status.session_id.as_deref(), Some(session_id.as_str()));

        bridge
            .continue_worker(agent_id.as_str().to_string(), "continue".to_string())
            .await
            .unwrap();
        assert_eq!(
            handles
                .orchestrator
                .lock()
                .unwrap()
                .pending_message_count(&agent_id)
                .unwrap(),
            1
        );

        bridge
            .stop_worker(agent_id.as_str().to_string())
            .await
            .unwrap();
        assert_eq!(
            handles
                .orchestrator
                .lock()
                .unwrap()
                .get(&agent_id)
                .unwrap()
                .status,
            AgentStatus::Cancelled
        );
    }

    #[tokio::test]
    async fn snapshot_counts_terminal_state_once_without_legacy_total_duplication() {
        let bridge = GuiAgentBridge::new();
        let baseline = bridge.snapshot().await;
        bridge
            .register_main_query(
                "query-success".to_string(),
                "successful query".to_string(),
                Some("session-a".to_string()),
            )
            .await
            .unwrap();
        bridge
            .finish_agent("query-success", true, Some("done".to_string()), None)
            .await;
        bridge
            .register_main_query(
                "query-failed".to_string(),
                "failed query".to_string(),
                Some("session-a".to_string()),
            )
            .await
            .unwrap();
        bridge
            .finish_agent("query-failed", false, None, Some("failed".to_string()))
            .await;

        let snapshot = bridge.snapshot().await;
        assert_eq!(snapshot.total_workers, baseline.total_workers + 2);
        assert_eq!(snapshot.active_workers, baseline.active_workers);
        assert_eq!(snapshot.completed_tasks, baseline.completed_tasks + 1);
        assert_eq!(snapshot.failed_tasks, baseline.failed_tasks + 1);
    }

    #[tokio::test]
    async fn waiting_for_message_agent_remains_visible_and_active() {
        let bridge = GuiAgentBridge::new();
        let baseline = bridge.snapshot().await;
        bridge.upsert_ui_state(AgentUiUpdate {
            id: "waiting-agent".to_string(),
            name: "worker".to_string(),
            role: "worker".to_string(),
            status: "waiting_for_message".to_string(),
            current_task: Some("await parent input".to_string()),
            activity: "waiting".to_string(),
            session_id: Some("session-waiting".to_string()),
            output: None,
            error: None,
            backgrounded: true,
        });

        let statuses = bridge.statuses(false).await;
        let waiting = statuses
            .iter()
            .find(|status| status.id == "waiting-agent")
            .unwrap();
        assert_eq!(waiting.status, "waiting_for_message");
        assert_eq!(
            bridge.snapshot().await.active_workers,
            baseline.active_workers + 1
        );
    }
}
