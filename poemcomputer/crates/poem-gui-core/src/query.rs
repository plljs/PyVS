//! 流式查询处理

use crate::api::ExecutedToolResult;
use crate::permission::{PermissionDecision, PermissionDecisionCallback};
use crate::runtime::GuiRuntime;
use poem_api::ApiCancellationToken;
use poem_cli::CliContext;
use poem_cli::sandbox_permissions::{
    SandboxNetworkPolicy, SandboxPromptDecision, resolve_sandbox_network_permission,
};
use poem_config::{ConfigError, ConfigOverrides, EnvConfig, PermissionsConfig};
use poem_core::{
    CancellationToken, EventSink, PermissionResolver, QueryControl, SandboxPermissionResolver,
};
use poem_i18n::{t, t_with_params};
use poem_permission::{PermissionRuleValue, PermissionUpdate};
use poem_protocol::{
    ContentBlock, Message, MessageRole, PermissionBehavior, PermissionRequest, PermissionResponse,
    QueryEvent, SandboxPermissionRequest, SandboxPermissionResponse, SessionId, ToolUse,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

/// Native input provenance; only host scheduling code constructs scheduled variants.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QueryOrigin {
    #[default]
    Human,
    Scheduled,
    MissedSchedule,
}

fn shared_query_error(error: poem_cli::CliError) -> String {
    match error {
        poem_cli::CliError::Cancelled => t("gui.queryCancelled"),
        error => error.to_string(),
    }
}

/// 查询请求
#[derive(Clone)]
pub struct QueryRequest {
    pub origin: QueryOrigin,
    pub prompt: String,
    pub user_content: Vec<ContentBlock>,
    pub session_id: Option<String>,
    pub history: Vec<Message>,
}

/// 查询响应
#[derive(Clone)]
pub struct QueryResponse {
    pub content: String,
    pub message_id: String,
    pub message: Message,
    /// 工具调用列表
    pub tool_calls: Vec<serde_json::Value>,
    /// 已执行工具结果。
    pub tool_results: Vec<ExecutedToolResult>,
}

/// 查询处理器
#[derive(Clone)]
pub struct QueryProcessor {
    #[allow(dead_code)]
    runtime: Arc<GuiRuntime>,
    working_directory: PathBuf,
    config_overrides: ConfigOverrides,
    permission_callback: Option<PermissionDecisionCallback>,
    cancellation_token: Option<ApiCancellationToken>,
    additional_roots: Vec<PathBuf>,
    ask_user_question_runtime:
        Option<Arc<dyn poem_tools::additional_tools::AskUserQuestionRuntime>>,
    mcp_elicitation_runtime: Option<poem_mcp::SharedMcpElicitationRuntime>,
    agent_event_callback: Option<Arc<dyn Fn(&str, &QueryEvent) + Send + Sync>>,
    plugin_command_binding: Option<poem_cli::plugin_command_binding::PluginCommandBinding>,
}

impl QueryProcessor {
    /// Install the transport's interactive approval bridge and cancellation token.
    pub fn with_permission_callback_and_cancellation(
        mut self,
        callback: PermissionDecisionCallback,
        token: ApiCancellationToken,
    ) -> Self {
        self.permission_callback = Some(callback);
        self.cancellation_token = Some(token);
        self
    }

    pub fn new(runtime: Arc<GuiRuntime>) -> Self {
        let working_directory = runtime.working_directory();

        Self {
            runtime,
            working_directory,
            config_overrides: ConfigOverrides::default(),
            permission_callback: None,
            cancellation_token: None,
            additional_roots: Vec::new(),
            ask_user_question_runtime: None,
            mcp_elicitation_runtime: None,
            agent_event_callback: None,
            plugin_command_binding: None,
        }
    }

    /// 使用显式工作区和 CLI 等效配置覆盖。
    pub fn with_workspace_and_overrides(
        runtime: Arc<GuiRuntime>,
        working_directory: PathBuf,
        config_overrides: ConfigOverrides,
    ) -> Self {
        Self {
            runtime,
            working_directory,
            config_overrides,
            permission_callback: None,
            cancellation_token: None,
            additional_roots: Vec::new(),
            ask_user_question_runtime: None,
            mcp_elicitation_runtime: None,
            agent_event_callback: None,
            plugin_command_binding: None,
        }
    }

    /// 使用工作区、权限回调、取消令牌和额外根目录。
    pub fn with_workspace_permission_callback_cancellation_and_additional_roots(
        runtime: Arc<GuiRuntime>,
        working_directory: PathBuf,
        permission_callback: PermissionDecisionCallback,
        cancellation_token: ApiCancellationToken,
        additional_roots: Vec<PathBuf>,
    ) -> Self {
        Self {
            runtime,
            working_directory,
            config_overrides: ConfigOverrides::default(),
            permission_callback: Some(permission_callback),
            cancellation_token: Some(cancellation_token),
            additional_roots,
            ask_user_question_runtime: None,
            mcp_elicitation_runtime: None,
            agent_event_callback: None,
            plugin_command_binding: None,
        }
    }

    pub fn with_ask_user_question_runtime(
        mut self,
        runtime: Arc<dyn poem_tools::additional_tools::AskUserQuestionRuntime>,
    ) -> Self {
        self.ask_user_question_runtime = Some(runtime);
        self
    }

    pub fn with_mcp_elicitation_runtime(
        mut self,
        runtime: poem_mcp::SharedMcpElicitationRuntime,
    ) -> Self {
        self.mcp_elicitation_runtime = Some(runtime);
        self
    }

    pub fn with_agent_event_callback(
        mut self,
        callback: Arc<dyn Fn(&str, &QueryEvent) + Send + Sync>,
    ) -> Self {
        self.agent_event_callback = Some(callback);
        self
    }

    pub fn with_plugin_command_binding(
        mut self,
        binding: Option<poem_cli::plugin_command_binding::PluginCommandBinding>,
    ) -> Self {
        self.plugin_command_binding = binding;
        self
    }

    pub fn with_config_overrides(mut self, overrides: ConfigOverrides) -> Self {
        self.config_overrides = overrides;
        self
    }

    /// 处理查询（带流式事件回调）
    pub async fn process_with_callback<F>(
        &self,
        request: QueryRequest,
        event_callback: F,
    ) -> Result<QueryResponse, String>
    where
        F: FnMut(&QueryEvent) + Send + 'static,
    {
        let api_response = run_shared_core_query_with_callback(
            self.runtime.clone(),
            self.working_directory.clone(),
            self.config_overrides.clone(),
            request.prompt.clone(),
            request.user_content.clone(),
            request.history.clone(),
            request
                .session_id
                .as_deref()
                .and_then(|id| SessionId::new(id.to_string()).ok()),
            self.permission_callback.clone(),
            self.cancellation_token.clone(),
            self.additional_roots.clone(),
            self.ask_user_question_runtime.clone(),
            self.mcp_elicitation_runtime.clone(),
            self.agent_event_callback.clone(),
            self.plugin_command_binding.clone(),
            request.origin,
            event_callback,
        )
        .await?;

        let message_id = uuid::Uuid::new_v4().to_string();

        Ok(QueryResponse {
            content: api_response.content,
            message_id,
            message: api_response.message,
            tool_calls: Vec::new(),
            tool_results: api_response.tool_results,
        })
    }

    /// 处理查询（返回完整响应）
    pub async fn process(&self, request: QueryRequest) -> Result<QueryResponse, String> {
        let api_response = run_shared_core_query_with_callback(
            self.runtime.clone(),
            self.working_directory.clone(),
            self.config_overrides.clone(),
            request.prompt.clone(),
            request.user_content.clone(),
            request.history.clone(),
            request
                .session_id
                .as_deref()
                .and_then(|id| SessionId::new(id.to_string()).ok()),
            self.permission_callback.clone(),
            self.cancellation_token.clone(),
            self.additional_roots.clone(),
            self.ask_user_question_runtime.clone(),
            self.mcp_elicitation_runtime.clone(),
            self.agent_event_callback.clone(),
            self.plugin_command_binding.clone(),
            request.origin,
            |_| {},
        )
        .await?;

        let response_content = api_response.content;

        let message_id = uuid::Uuid::new_v4().to_string();

        Ok(QueryResponse {
            content: response_content,
            message_id,
            message: api_response.message,
            tool_calls: Vec::new(),
            tool_results: api_response.tool_results,
        })
    }
}

/// 通过相同的 CLI/TUI 核心运行时执行 GUI 请求。
///
/// 这是唯一的 GUI 到核心适配器：GUI 调用方提供工作区、
/// 显式 CLI 等效覆盖、权限提示和取消；实际的模型循环、工具注册表、
/// MCP 连接生命周期、记忆、技能、会话和历史逻辑留在
/// `poem-cli::runtime` 内部。
pub async fn run_shared_core_query_with_callback<F>(
    runtime: Arc<GuiRuntime>,
    working_directory: PathBuf,
    config_overrides: ConfigOverrides,
    prompt: String,
    user_content: Vec<ContentBlock>,
    mut history: Vec<Message>,
    session_id: Option<SessionId>,
    permission_callback: Option<PermissionDecisionCallback>,
    cancellation_token: Option<ApiCancellationToken>,
    additional_roots: Vec<PathBuf>,
    ask_user_question_runtime: Option<
        Arc<dyn poem_tools::additional_tools::AskUserQuestionRuntime>,
    >,
    mcp_elicitation_runtime: Option<poem_mcp::SharedMcpElicitationRuntime>,
    agent_event_callback: Option<Arc<dyn Fn(&str, &QueryEvent) + Send + Sync>>,
    plugin_command_binding: Option<poem_cli::plugin_command_binding::PluginCommandBinding>,
    origin: QueryOrigin,
    event_callback: F,
) -> Result<crate::api::ApiCallResponse, String>
where
    F: FnMut(&QueryEvent) + Send + 'static,
{
    let session_id = match session_id {
        Some(session_id) => session_id,
        None => SessionId::new(format!("gui-{}", uuid::Uuid::new_v4()))
            .map_err(|error| format!("failed to create GUI session id: {error}"))?,
    };
    let resolver_overrides = config_overrides.clone();
    let mut fresh_context =
        load_cli_context_for_gui_workspace_with_overrides(&working_directory, config_overrides)
            .map_err(|error| {
                t_with_params(
                    "guiCore.query.loadContextFailed",
                    &[("error", &error.to_string())],
                )
            })?;
    poem_cli::memos_local_services::apply_local_services_config(&mut fresh_context);
    runtime.refresh_permission_session_rules();
    let bundle_path = poem_config::cache_migration::workspace_state_directory(&working_directory)
        .join("sessions")
        .join(session_id.as_str())
        .join("bundle.v1.json");
    if bundle_path.exists() {
        let envelope = poem_session::SessionBundleEnvelope::read_from(&bundle_path)
            .map_err(|error| format!("GUI session runtime bundle is invalid: {error}"))?;
        poem_cli::session::apply_restored_bundle_runtime(&mut fresh_context, &envelope)
            .map_err(|error| error.to_string())?;
    }
    let addressed_mcp = match parse_addressed_mcp(&prompt)? {
        Some(addressed) => Some(addressed),
        None if origin == QueryOrigin::Human && !prompt.trim().starts_with('@') => {
            // Follow-up routing must also survive application restart, not
            // depend solely on the frontend's process-local Map.
            runtime
                .session_handler
                .get_messages_for_session(session_id.as_str())
                .iter()
                .rev()
                .find(|message| message.role == "user" && message.content.trim().starts_with('@'))
                .and_then(|message| parse_addressed_mcp(&message.content).ok().flatten())
                .map(|(server, _)| (server, prompt.clone()))
        }
        None => None,
    };
    let shared_context = runtime.cli_context_for_session(session_id.as_str(), fresh_context)?;
    let mut context = shared_context.lock();
    if let Some((server, _)) = addressed_mcp.as_ref() {
        let selector = if origin == QueryOrigin::Human {
            "The user explicitly selected"
        } else {
            "The stored scheduled task selected"
        };
        history.push(Message::text(MessageRole::System, format!(
            "{selector} MCP server {server}. This is an MCP integration, not a Skill. Use its advertised mcp__ tools for editing and saving, checking each result. Do not call Skill with builtin-mcp IDs, search for interpreters, copy bundled runtimes, or create replacement Python/Node clients. If the requested operation is unavailable, report the actual missing capability."
        )));
    }
    context.session_agent_state = runtime.session_agent_state.clone();
    context.mcp_server_manager = Some(runtime.ide_mcp_server_manager.clone());
    for path in additional_roots {
        let path = path.to_string_lossy().to_string();
        if !context.additional_working_dirs.contains(&path) {
            context.additional_working_dirs.push(path);
        }
    }
    context.ask_user_question_runtime = ask_user_question_runtime;
    context.mcp_elicitation_runtime = mcp_elicitation_runtime;
    let provider = poem_cli::runtime::build_http_provider(&context)
        .ok_or_else(|| t("guiCore.query.missingApiConfig"))?;
    let core_token = CancellationToken::new();
    let gui_api_token = cancellation_token.or_else(|| runtime.current_cancellation_token());
    // Dropping the sender ends the bridge on success and every early return;
    // an old completed query must not later cancel a shared remote runtime.
    let _cancellation_bridge = gui_api_token.map(|api_token| {
        bridge_gui_cancellation(
            api_token,
            core_token.clone(),
            context.remote_cancellation.clone(),
        )
    });
    let callback = Arc::new(Mutex::new(event_callback));
    let agent_callback = agent_event_callback.map(|agent_callback| {
        Arc::new(move |agent_id: &str, event: &QueryEvent| {
            agent_callback(agent_id, event);
        }) as Arc<dyn Fn(&str, &QueryEvent) + Send + Sync>
    });
    let mut sink = CallbackEventSink {
        callback: callback.clone(),
        events: Vec::new(),
    };
    // The shared CLI runtime creates child contexts by cloning this context.
    // Keeping the bridge here lets every child query publish its own events
    // without adding another callback parameter to the core query API.
    context.agent_event_callback = agent_callback;
    install_gui_permission_resolvers_with_overrides(
        &mut context,
        &runtime,
        &session_id,
        permission_callback,
        resolver_overrides,
    );
    // The GUI context is rebuilt for every query/session, while the runtime
    // controller is process-scoped. Synchronize it against the current
    // context before taking leases so project and bundled MCP configuration
    // is connected for this session too.
    let mcp_runtime = runtime.mcp_runtime_for_context(&context)?;
    mcp_runtime
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .sync(&context);
    if let Some((server, _)) = addressed_mcp.as_ref() {
        let epoch = mcp_runtime
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .capture_server_epoch(server);
        let cancellation = poem_mcp::McpCancellationToken::new();
        let control = poem_mcp::McpRequestControl::new(cancellation.clone());
        std::thread::scope(|scope| {
            let (done, receiver) = std::sync::mpsc::channel::<()>();
            let core_cancellation = core_token.clone();
            scope.spawn(move || {
                while receiver.recv_timeout(Duration::from_millis(10))
                    == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                {
                    if core_cancellation.is_cancelled() {
                        cancellation.cancel();
                        break;
                    }
                }
            });
            let result =
                poem_cli::mcp_runtime_controller::McpRuntimeController::ensure_shared_provider(
                    &mcp_runtime,
                    &context,
                    server,
                    epoch,
                    &control,
                )
                .map_err(|error| error.to_string());
            drop(done);
            result
        })?;
    }
    let mcp_provider_leases = {
        let mut controller = mcp_runtime.lock().unwrap_or_else(|e| e.into_inner());
        let leases = controller.provider_leases(&context);
        if let Some((server, _)) = addressed_mcp.as_ref() {
            let diagnostic = controller
                .diagnostics()
                .into_iter()
                .find(|item| item.name == *server);
            let tool_count = diagnostic.as_ref().map(|item| item.tool_count).unwrap_or(0);
            if !leases.contains_key(server) || tool_count == 0 {
                return Err(format!(
                    "MCP {server} is unavailable; refusing ordinary-chat fallback. Diagnostic: {diagnostic:?}"
                ));
            }
        }
        leases
    };
    let mut command_context = context.clone();
    command_context.expected_plugin_command = plugin_command_binding;
    command_context.require_plugin_command_binding = true;
    let mut query_prompt = addressed_mcp
        .as_ref()
        .map(|(_, task)| task.as_str())
        .unwrap_or(&prompt)
        .to_string();
    if origin == QueryOrigin::Scheduled {
        use poem_tools::additional_tools::{
            build_cron_lead_pending_notification, cron_notification_for_model,
        };
        let (model, _) = poem_cli::runtime::selected_query_model(&command_context);
        query_prompt = cron_notification_for_model(
            &build_cron_lead_pending_notification(query_prompt),
            Some(&model),
        )
        .value;
    }
    poem_cli::runtime::run_core_query_with_provider_history_sink_control_content_session_and_mcp_providers(
        &command_context,
        &query_prompt,
        user_content,
        Vec::new(),
        &mut history,
        provider,
        None,
        None,
        None,
        &mut sink,
        QueryControl::with_cancellation_token(core_token),
        Some(session_id.clone()),
        mcp_provider_leases,
        origin != QueryOrigin::Human,
    )
    .map_err(shared_query_error)?;

    poem_cli::context_state::save_query_context_state(&context, &session_id, &history)
        .map_err(|e| format!("shared model snapshot failed: {e}"))?;
    let checkpoint_path =
        crate::model_context::checkpoint_path(&working_directory, session_id.as_str());
    if checkpoint_path.exists()
        || sink
            .events
            .iter()
            .any(|event| matches!(event, QueryEvent::ContextCompacted { .. }))
    {
        if let Some(covered) = runtime
            .session_handler
            .get_messages_for_session(session_id.as_str())
            .into_iter()
            .rev()
            .find(|message| message.role == "assistant")
        {
            crate::model_context::ModelContextCheckpoint {
                covered_message_id: covered.id,
                summary_message_id: runtime
                    .session_handler
                    .get_messages_for_session(session_id.as_str())
                    .iter()
                    .rev()
                    .find(|message| message.status == "context_summary")
                    .map(|message| message.id.clone()),
                messages: history,
            }
            .save(&checkpoint_path)
            .map_err(|error| format!("model context checkpoint failed: {error}"))?;
        }
    }
    if prompt.trim().starts_with("@builtin-mcp-") {
        if let Some((server, _)) = addressed_mcp.as_ref() {
            let calls = sink
                .events
                .iter()
                .filter_map(|event| match event {
                    QueryEvent::ToolStarted { tool_use } if tool_use.is_mcp_call_for(server) => {
                        Some(tool_use.id.clone())
                    }
                    _ => None,
                })
                .collect::<std::collections::HashSet<_>>();
            let succeeded = sink.events.iter().any(|event| matches!(event,
                QueryEvent::ToolFinished { result } if !result.is_error && calls.contains(&result.tool_use_id)));
            if !succeeded
                && !sink
                    .events
                    .iter()
                    .any(|event| matches!(event, QueryEvent::Error { .. }))
            {
                return Err(format!(
                    "MCP {server} connected, but no successful tool result was received; no CAD operation has been verified."
                ));
            }
        }
    }
    Ok(events_to_api_response(&sink.events))
}

fn parse_addressed_mcp(prompt: &str) -> Result<Option<(String, String)>, String> {
    let Some(rest) = prompt.trim().strip_prefix("@builtin-mcp-") else {
        return Ok(None);
    };
    let split = rest.find(char::is_whitespace).unwrap_or(rest.len());
    let (server, task) = rest.split_at(split);
    if server.is_empty() || task.trim().is_empty() {
        return Err("MCP mention requires a server name and a task".to_string());
    }
    Ok(Some((server.to_string(), task.trim().to_string())))
}

#[cfg(test)]
mod addressed_mcp_tests {
    #[test]
    fn parses_mcp_mentions_without_treating_them_as_skills() {
        assert_eq!(
            super::parse_addressed_mcp(" @builtin-mcp-kicad\t画一个转接板 ").unwrap(),
            Some(("kicad".into(), "画一个转接板".into()))
        );
        assert!(super::parse_addressed_mcp("@builtin-mcp-kicad").is_err());
        assert_eq!(
            super::parse_addressed_mcp("@builtin-skill-pdf read").unwrap(),
            None
        );
        assert_eq!(
            super::parse_addressed_mcp("explain @builtin-mcp-kicad").unwrap(),
            None
        );
    }
}

pub fn install_gui_permission_resolvers(
    context: &mut CliContext,
    runtime: &Arc<GuiRuntime>,
    session_id: &SessionId,
    permission_callback: Option<PermissionDecisionCallback>,
) {
    install_gui_permission_resolvers_with_overrides(
        context,
        runtime,
        session_id,
        permission_callback,
        ConfigOverrides::default(),
    );
}

/// Install GUI permission resolvers while retaining the explicit runtime
/// overrides used to construct the query context. Persisted settings are
/// reloaded by the resolver for every permission request, so changes made by
/// another frontend or process become effective without restarting the query.
pub fn install_gui_permission_resolvers_with_overrides(
    context: &mut CliContext,
    runtime: &Arc<GuiRuntime>,
    session_id: &SessionId,
    permission_callback: Option<PermissionDecisionCallback>,
    config_overrides: ConfigOverrides,
) {
    runtime.refresh_permission_session_rules_for_config(&context.workspace_root, &config_overrides);
    let sandbox_policy = SandboxNetworkPolicy::from_permissions_and_sandbox(
        &context.runtime_config.project.permissions,
        context.runtime_config.project.sandbox.as_ref(),
    );
    context.permission_resolver = Some(Arc::new(
        GuiCorePermissionResolver::new_with_overrides(
            permission_callback.clone(),
            runtime.permission_session_allow_rules.clone(),
            session_id.as_str().to_string(),
            context.workspace_root.clone(),
            context.runtime_config.project.permissions.allow.clone(),
            context.runtime_config.project.permissions.deny.clone(),
            context.runtime_config.project.permissions.ask.clone(),
            config_overrides.clone(),
            true,
        )
        .with_runtime(runtime.clone()),
    ));
    context.sandbox_permission_resolver = Some(Arc::new(GuiCoreSandboxPermissionResolver {
        policy: sandbox_policy,
        callback: permission_callback,
        workspace_root: Some(context.workspace_root.clone()),
        config_overrides: Some(config_overrides),
        runtime: Some(runtime.clone()),
        session_id: Some(session_id.as_str().to_string()),
    }));
}

struct CallbackEventSink<F>
where
    F: FnMut(&QueryEvent) + Send,
{
    callback: Arc<Mutex<F>>,
    events: Vec<QueryEvent>,
}

impl<F> EventSink for CallbackEventSink<F>
where
    F: FnMut(&QueryEvent) + Send,
{
    fn emit(&mut self, event: QueryEvent) -> bool {
        if let Ok(mut callback) = self.callback.lock() {
            (callback)(&event);
        }
        self.events.push(event);
        true
    }

    fn emitted_count(&self) -> usize {
        self.events.len()
    }
}

struct GuiCorePermissionResolver {
    callback: Option<PermissionDecisionCallback>,
    session_allow_rules: Arc<Mutex<std::collections::HashMap<String, Vec<PermissionRuleValue>>>>,
    session_id: String,
    workspace_root: PathBuf,
    /// 从 settings.json 加载的 allow 规则，在弹出对话框前检查。
    ///
    /// These vectors are retained as a fallback if a settings file is
    /// temporarily unreadable. Normal resolution reloads the shared config.
    saved_allow_rules: Vec<String>,
    saved_deny_rules: Vec<String>,
    saved_ask_rules: Vec<String>,
    config_overrides: ConfigOverrides,
    reload_from_disk: bool,
    /// Configuration generation captured when this resolver was built.
    session_epoch: AtomicU64,
    /// Shared GUI runtime owns the process-wide policy fingerprint. Test and
    /// standalone adapters without a runtime fall back to the local one below.
    runtime: Option<Arc<GuiRuntime>>,
    /// Content fingerprint of the shared permission sources at construction.
    /// A change made by another GUI/TUI/CLI process invalidates all in-memory
    /// session grants before the next request is evaluated.
    permission_fingerprint: Option<Arc<RwLock<Option<u64>>>>,
}

impl GuiCorePermissionResolver {
    fn session_rules(
        &self,
    ) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, Vec<PermissionRuleValue>>>
    {
        self.session_allow_rules.lock().unwrap_or_else(|poisoned| {
            tracing::error!(
                session_id = %self.session_id,
                "GUI permission session rule lock was poisoned; recovering protected state"
            );
            poisoned.into_inner()
        })
    }

    #[cfg(test)]
    fn new(
        callback: Option<PermissionDecisionCallback>,
        session_allow_rules: Arc<
            Mutex<std::collections::HashMap<String, Vec<PermissionRuleValue>>>,
        >,
        session_id: String,
        workspace_root: PathBuf,
        saved_allow_rules: Vec<String>,
        saved_deny_rules: Vec<String>,
        saved_ask_rules: Vec<String>,
    ) -> Self {
        Self::new_with_overrides(
            callback,
            session_allow_rules,
            session_id,
            workspace_root,
            saved_allow_rules,
            saved_deny_rules,
            saved_ask_rules,
            ConfigOverrides::default(),
            false,
        )
    }

    fn new_with_overrides(
        callback: Option<PermissionDecisionCallback>,
        session_allow_rules: Arc<
            Mutex<std::collections::HashMap<String, Vec<PermissionRuleValue>>>,
        >,
        session_id: String,
        workspace_root: PathBuf,
        saved_allow_rules: Vec<String>,
        saved_deny_rules: Vec<String>,
        saved_ask_rules: Vec<String>,
        config_overrides: ConfigOverrides,
        reload_from_disk: bool,
    ) -> Self {
        let permission_fingerprint = reload_from_disk.then(|| {
            Arc::new(RwLock::new(Some(
                poem_config::permission_config_fingerprint(&workspace_root, &config_overrides),
            )))
        });
        Self {
            callback,
            session_allow_rules,
            session_id,
            workspace_root,
            saved_allow_rules,
            saved_deny_rules,
            saved_ask_rules,
            config_overrides,
            reload_from_disk,
            session_epoch: AtomicU64::new(crate::runtime::permission_config_epoch()),
            runtime: None,
            permission_fingerprint,
        }
    }

    fn with_runtime(mut self, runtime: Arc<GuiRuntime>) -> Self {
        self.runtime = Some(runtime);
        self
    }

    fn refresh_session_state(&self) {
        let current_epoch = crate::runtime::permission_config_epoch();
        let previous_epoch = self.session_epoch.swap(current_epoch, Ordering::AcqRel);
        if previous_epoch != current_epoch {
            self.session_allow_rules
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clear();
        }

        if !self.reload_from_disk {
            return;
        }
        if let Some(runtime) = self.runtime.as_ref() {
            runtime.refresh_permission_session_rules_for_config(
                &self.workspace_root,
                &self.config_overrides,
            );
            if let Some(fingerprint) = self.permission_fingerprint.as_ref() {
                let current = poem_config::permission_config_fingerprint(
                    &self.workspace_root,
                    &self.config_overrides,
                );
                if let Ok(mut stored) = fingerprint.write() {
                    *stored = Some(current);
                }
            }
            return;
        }
        let current = poem_config::permission_config_fingerprint(
            &self.workspace_root,
            &self.config_overrides,
        );
        if let Some(fingerprint) = self.permission_fingerprint.as_ref() {
            let changed = fingerprint
                .read()
                .map(|stored| *stored != Some(current))
                .unwrap_or(true);
            if changed {
                self.session_allow_rules
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clear();
            }
            if let Ok(mut stored) = fingerprint.write() {
                *stored = Some(current);
            }
        }
    }

    fn current_permissions(&self) -> Result<PermissionsConfig, poem_config::ConfigError> {
        // Invalidate session grants before loading. An invalid configuration
        // must clear old authorization immediately so repairing it cannot
        // resurrect a grant created under the previous policy.
        self.refresh_session_state();
        if !self.reload_from_disk {
            return Ok(PermissionsConfig {
                allow: self.saved_allow_rules.clone(),
                deny: self.saved_deny_rules.clone(),
                ask: self.saved_ask_rules.clone(),
                ..PermissionsConfig::default()
            });
        }
        let resolved = match poem_config::load_runtime_config(
            &self.workspace_root,
            None,
            crate::query::cli_env_config_from_process(),
            self.config_overrides.clone(),
        ) {
            Ok(resolved) => resolved,
            Err(error) => {
                tracing::warn!(
                    workspace = %self.workspace_root.display(),
                    error = %error,
                    "failed to reload GUI permission settings; denying until configuration is valid"
                );
                return Err(error);
            }
        };

        Ok(resolved.project.permissions)
    }

    fn current_preset(&self) -> Option<String> {
        let session_override = crate::runtime::session_permission_override(&self.session_id);
        if !self.reload_from_disk && session_override.is_none() {
            return None;
        }
        let resolved = poem_config::load_runtime_config(
            &self.workspace_root,
            None,
            crate::query::cli_env_config_from_process(),
            self.config_overrides.clone(),
        )
        .ok();
        // 会话级覆盖优先于全局档位；只有 dontAsk 这种收紧型模式仍然压过它。
        if let Some(session_override) = session_override {
            let dont_ask = resolved.as_ref().is_some_and(|resolved| {
                poem_cli::permission_presets::is_dont_ask_mode(&resolved.project.permission_mode)
            });
            return Some(if dont_ask {
                "dont_ask".to_string()
            } else {
                session_override.level
            });
        }
        resolved.and_then(|resolved| {
            poem_cli::permission_presets::effective_preset_name(
                &resolved.project.permission_mode,
                resolved.project.sandbox.as_ref(),
            )
            .map(str::to_string)
        })
    }

    fn saved_effect(
        &self,
        request: &PermissionRequest,
    ) -> Result<Option<poem_permission::PermissionEffect>, poem_config::ConfigError> {
        let permissions = self.current_permissions()?;
        Ok(poem_permission::evaluate_permission_rules(
            &permissions.allow,
            &permissions.deny,
            &permissions.ask,
            &request.tool_name,
            request.tool_input_json.as_deref(),
        ))
    }

    fn request_updates(request: &PermissionRequest) -> Option<Vec<PermissionUpdate>> {
        let canonical = poem_cli::permission_updates::permission_updates_json_from_sources(
            request.permission_updates_json.as_deref(),
            request.tool_input_json.as_deref(),
        )?;
        poem_cli::permission_updates::parse_permission_updates_json(&canonical).ok()
    }

    fn allow_rules(updates: &[PermissionUpdate]) -> Vec<PermissionRuleValue> {
        updates
            .iter()
            .flat_map(|update| match update {
                PermissionUpdate::AddRules {
                    rules,
                    behavior: poem_permission::PermissionBehavior::Allow,
                    ..
                }
                | PermissionUpdate::ReplaceRules {
                    rules,
                    behavior: poem_permission::PermissionBehavior::Allow,
                    ..
                } => rules.clone(),
                _ => Vec::new(),
            })
            .collect()
    }

    fn request_allow_rules(request: &PermissionRequest) -> Vec<PermissionRuleValue> {
        if let Some(updates) = Self::request_updates(request) {
            let rules = Self::allow_rules(&updates);
            if !rules.is_empty() {
                return rules;
            }
        }
        file_session_rule(
            request,
            PermissionDecision::AllowSession,
            std::path::Path::new(""),
        )
        .into_iter()
        .collect()
    }

    fn is_session_allowed(&self, request: &PermissionRequest) -> bool {
        self.refresh_session_state();
        let rules = Self::request_allow_rules(request);
        if rules.is_empty() {
            return false;
        }
        let sessions = self.session_rules();
        let Some(allowed) = sessions.get(&self.session_id) else {
            return false;
        };
        rules.iter().all(|requested| {
            allowed
                .iter()
                .any(|rule| permission_rule_covers(rule, requested))
        })
    }

    fn apply_session_updates(&self, request: &PermissionRequest, decision: PermissionDecision) {
        self.refresh_session_state();
        let rules = if matches!(
            decision,
            PermissionDecision::AllowPoemSession | PermissionDecision::AllowGlobalPoemSession
        ) {
            file_session_rule(request, decision, &self.workspace_root)
                .into_iter()
                .collect()
        } else {
            Self::request_allow_rules(request)
        };
        if rules.is_empty() {
            return;
        }
        let mut sessions = self.session_rules();
        let allowed = sessions.entry(self.session_id.clone()).or_default();
        for rule in rules {
            if !allowed.contains(&rule) {
                allowed.push(rule);
            }
        }
    }
}

fn file_session_rule(
    request: &PermissionRequest,
    decision: PermissionDecision,
    workspace_root: &std::path::Path,
) -> Option<PermissionRuleValue> {
    let field = match request.tool_name.trim().to_ascii_lowercase().as_str() {
        "read" | "write" | "edit" => "file_path",
        "notebookedit" => "notebook_path",
        // Shell requests remember the exact command text for this session, so a
        // repeated identical command is not prompted again. Broader scopes stay
        // on the explicit always-allow path.
        "bash" | "powershell" if matches!(decision, PermissionDecision::AllowSession) => {
            let input =
                serde_json::from_str::<serde_json::Value>(request.tool_input_json.as_deref()?)
                    .ok()?;
            let command = ["command", "cmd", "shell_command", "script"]
                .iter()
                .find_map(|key| input.get(*key).and_then(serde_json::Value::as_str))?
                .trim();
            if command.is_empty() || command.len() > 4096 {
                return None;
            }
            return Some(PermissionRuleValue::tool_content(
                request.tool_name.clone(),
                command.to_string(),
            ));
        }
        _ => return None,
    };
    let input =
        serde_json::from_str::<serde_json::Value>(request.tool_input_json.as_deref()?).ok()?;
    let path = input.get(field)?.as_str()?.trim();
    if path.is_empty() {
        return None;
    }
    let normalized = path.replace('\\', "/");
    let directory = match decision {
        PermissionDecision::AllowPoemSession => workspace_root
            .join(".poem")
            .to_string_lossy()
            .replace('\\', "/"),
        PermissionDecision::AllowGlobalPoemSession => dirs::home_dir()?
            .join(".poem")
            .to_string_lossy()
            .replace('\\', "/"),
        _ => normalized
            .rsplit_once('/')
            .map(|(parent, _)| parent.to_string())
            .unwrap_or_else(|| ".".to_string()),
    };
    let pattern = if directory.is_empty() {
        "/**".to_string()
    } else {
        format!("{}/**", directory.trim_end_matches('/'))
    };
    Some(PermissionRuleValue::tool_content(
        request.tool_name.clone(),
        pattern,
    ))
}

fn permission_rule_covers(allowed: &PermissionRuleValue, requested: &PermissionRuleValue) -> bool {
    if allowed.tool_name != requested.tool_name {
        return false;
    }
    match (&allowed.rule_content, &requested.rule_content) {
        (None, None) => true,
        (Some(allowed), Some(requested))
            if allowed.ends_with("/**") && requested.ends_with("/**") =>
        {
            let allowed_root = allowed.trim_end_matches("/**").trim_end_matches('/');
            let requested_root = requested.trim_end_matches("/**").trim_end_matches('/');
            // 含 `..` 的目录不参与范围判断：不能借已有授权走出它的目录。
            if requested_root
                .replace('\\', "/")
                .split('/')
                .any(|part| part == "..")
            {
                return false;
            }
            // Windows 文件系统不区分大小写，也可能混用 `\` 和 `/`：按同一目录比较，
            // 否则同一目录只因写法不同就会被反复询问。
            let fold = |value: &str| {
                let unified = value.replace('\\', "/");
                if cfg!(windows) {
                    unified.to_ascii_lowercase()
                } else {
                    unified
                }
            };
            let (allowed_root, requested_root) = (fold(allowed_root), fold(requested_root));
            requested_root == allowed_root
                || requested_root
                    .strip_prefix(allowed_root.as_str())
                    .is_some_and(|suffix| suffix.starts_with('/'))
        }
        _ => allowed == requested,
    }
}

impl PermissionResolver for GuiCorePermissionResolver {
    fn resolve(
        &self,
        request: &PermissionRequest,
        fallback: &PermissionBehavior,
    ) -> PermissionResponse {
        let input = request
            .tool_input_json
            .as_deref()
            .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
            .unwrap_or_else(|| serde_json::json!({}));

        // Persisted rules are authoritative across GUI/TUI/CLI and must be
        // evaluated before the global fallback mode.  Previously GUI returned
        // immediately for `fallback = Allow`, bypassing saved deny/ask rules;
        // this made a configured whitelist/deny list appear ineffective when
        // permission mode was set to allow/bypass.
        let saved_effect = match self.saved_effect(request) {
            Ok(effect) => effect,
            Err(error) => {
                tracing::warn!(
                    workspace = %self.workspace_root.display(),
                    error = %error,
                    tool_name = %request.tool_name,
                    "denying GUI permission request because settings could not be loaded"
                );
                return PermissionResponse::new(
                    request.tool_use_id.clone(),
                    PermissionBehavior::Deny,
                    Some(format!(
                        "permission configuration could not be loaded; request denied: {error}"
                    )),
                );
            }
        };
        if !matches!(saved_effect, Some(poem_permission::PermissionEffect::Deny))
            && let Some(preset) = self.current_preset()
            && (preset != "dont_ask" || saved_effect.is_none())
        {
            let behavior = poem_cli::permission_presets::preset_behavior(
                &preset,
                &request.tool_name,
                &input,
                &self.workspace_root,
            );
            if behavior == PermissionBehavior::Ask {
                // 之前已在本会话同意过的同类操作不再重复询问。
                if self.is_session_allowed(request) {
                    return PermissionResponse::new(
                        request.tool_use_id.clone(),
                        PermissionBehavior::Allow,
                        Some("gui session permission rule matched".to_string()),
                    );
                }
                let permission_updates_json =
                    poem_cli::permission_updates::permission_updates_json_from_sources(
                        request.permission_updates_json.as_deref(),
                        request.tool_input_json.as_deref(),
                    );
                let resolution = self.callback.as_ref().map(|callback| {
                    callback(
                        request.tool_use_id.as_str(),
                        &request.tool_name,
                        &input,
                        permission_updates_json.as_deref(),
                        request.worker_name.as_deref(),
                    )
                });
                // 用户选了“允许本次会话”等：记录放行，后续同类请求不再弹窗。
                if let Some(resolution) = resolution.as_ref()
                    && resolution.decision.applies_session_updates()
                {
                    self.apply_session_updates(request, resolution.decision);
                }
                return PermissionResponse::new(
                    request.tool_use_id.clone(),
                    if resolution.as_ref().is_some_and(|r| r.decision.allows()) {
                        PermissionBehavior::Allow
                    } else {
                        PermissionBehavior::Deny
                    },
                    resolution.and_then(|r| r.message),
                );
            }
            return PermissionResponse::new(
                request.tool_use_id.clone(),
                behavior,
                Some(format!("permission preset: {preset}")),
            );
        }
        if let Some(effect) = saved_effect {
            match effect {
                poem_permission::PermissionEffect::Deny => {
                    return PermissionResponse::new(
                        request.tool_use_id.clone(),
                        PermissionBehavior::Deny,
                        Some(format!(
                            "denied by saved permission rule in settings.json (tool: {}); review permissions.deny in effective user/project/local settings; explicit deny rules take precedence over full-access mode",
                            request.tool_name
                        )),
                    );
                }
                poem_permission::PermissionEffect::Allow => {
                    // Explicit persisted allow rules are authoritative over the
                    // global fallback mode, including `permission_mode=deny`.
                    // Keeping a fallback-Deny guard here made GUI diverge from
                    // TUI/CLI and caused configured whitelists to be ignored.
                    return PermissionResponse::new(
                        request.tool_use_id.clone(),
                        PermissionBehavior::Allow,
                        Some("allowed by saved permission rule in settings.json".to_string()),
                    );
                }
                poem_permission::PermissionEffect::Ask => {
                    if self.current_preset().as_deref() == Some("dont_ask") {
                        return PermissionResponse::new(
                            request.tool_use_id.clone(),
                            PermissionBehavior::Deny,
                            Some("permission denied (dontAsk mode)".into()),
                        );
                    }
                    // Explicit ask always forces an interactive decision,
                    // even when the global mode is allow/bypass.
                    if let Some(callback) = &self.callback {
                        let permission_updates_json =
                            poem_cli::permission_updates::permission_updates_json_from_sources(
                                request.permission_updates_json.as_deref(),
                                request.tool_input_json.as_deref(),
                            );
                        let resolution = callback(
                            request.tool_use_id.as_str(),
                            &request.tool_name,
                            &input,
                            permission_updates_json.as_deref(),
                            request.worker_name.as_deref(),
                        );
                        let decision = resolution.decision;
                        if decision.applies_session_updates() {
                            self.apply_session_updates(request, decision);
                        }
                        let behavior = if decision.allows() {
                            PermissionBehavior::Allow
                        } else {
                            PermissionBehavior::Deny
                        };
                        return PermissionResponse::new(
                            request.tool_use_id.clone(),
                            behavior.clone(),
                            resolution.message,
                        );
                    }
                    return PermissionResponse::new(
                        request.tool_use_id.clone(),
                        PermissionBehavior::Deny,
                        Some(
                            "denied because configured permissions.ask requires interaction"
                                .to_string(),
                        ),
                    );
                }
            }
        }

        let behavior = match fallback {
            PermissionBehavior::Allow => PermissionBehavior::Allow,
            PermissionBehavior::Deny => PermissionBehavior::Deny,
            PermissionBehavior::Ask => {
                if self.is_session_allowed(request) {
                    tracing::debug!(
                        tool_use_id = %request.tool_use_id.as_str(),
                        tool_name = %request.tool_name,
                        "GUI session permission rule matched"
                    );
                    return PermissionResponse::new(
                        request.tool_use_id.clone(),
                        PermissionBehavior::Allow,
                        Some("gui session permission rule matched".to_string()),
                    );
                }
                if let Some(callback) = &self.callback {
                    tracing::debug!(
                        tool_use_id = %request.tool_use_id.as_str(),
                        tool_name = %request.tool_name,
                        "requesting GUI permission decision"
                    );
                    let permission_updates_json =
                        poem_cli::permission_updates::permission_updates_json_from_sources(
                            request.permission_updates_json.as_deref(),
                            request.tool_input_json.as_deref(),
                        );
                    let resolution = callback(
                        request.tool_use_id.as_str(),
                        &request.tool_name,
                        &input,
                        permission_updates_json.as_deref(),
                        request.worker_name.as_deref(),
                    );
                    tracing::debug!(
                        tool_use_id = %request.tool_use_id.as_str(),
                        decision = ?resolution.decision,
                        message = ?resolution.message,
                        "GUI permission decision received"
                    );
                    let decision = resolution.decision;
                    if decision.applies_session_updates() {
                        self.apply_session_updates(request, decision);
                    }
                    let behavior = if decision.allows() {
                        PermissionBehavior::Allow
                    } else {
                        PermissionBehavior::Deny
                    };
                    return PermissionResponse::new(
                        request.tool_use_id.clone(),
                        behavior.clone(),
                        resolution.message,
                    );
                } else {
                    tracing::warn!(
                        tool_use_id = %request.tool_use_id.as_str(),
                        tool_name = %request.tool_name,
                        "denying GUI permission request because no decision callback is installed"
                    );
                    PermissionBehavior::Deny
                }
            }
        };
        PermissionResponse::new(request.tool_use_id.clone(), behavior, None)
    }

    fn uses_live_configuration(&self) -> bool {
        self.reload_from_disk
    }

    fn live_configuration_changed(&self) -> bool {
        if !self.reload_from_disk {
            return false;
        }
        let current = poem_config::permission_config_fingerprint(
            &self.workspace_root,
            &self.config_overrides,
        );
        self.permission_fingerprint
            .as_ref()
            .and_then(|fingerprint| {
                fingerprint
                    .read()
                    .ok()
                    .map(|stored| *stored != Some(current))
            })
            .unwrap_or(true)
    }

    fn requires_policy_evaluation(&self, tool_use: &ToolUse) -> bool {
        if self.current_preset().is_some() {
            return true;
        }
        match self.current_permissions() {
            Ok(permissions) => poem_permission::evaluate_permission_rules(
                &permissions.allow,
                &permissions.deny,
                &permissions.ask,
                &tool_use.name,
                Some(&tool_use.input_json),
            )
            .is_some(),
            Err(_) => true,
        }
    }
}

/// 沙箱解析器使用的有效档位：会话级覆盖优先，dontAsk 仍然压过它。
fn sandbox_effective_preset(
    session_id: Option<&str>,
    mode: &str,
    sandbox: Option<&serde_json::Value>,
) -> Option<String> {
    if !poem_cli::permission_presets::is_dont_ask_mode(mode)
        && let Some(session_override) =
            session_id.and_then(crate::runtime::session_permission_override)
    {
        return Some(session_override.level);
    }
    poem_cli::permission_presets::effective_preset_name(mode, sandbox).map(str::to_string)
}

struct GuiCoreSandboxPermissionResolver {
    policy: SandboxNetworkPolicy,
    callback: Option<PermissionDecisionCallback>,
    workspace_root: Option<PathBuf>,
    config_overrides: Option<ConfigOverrides>,
    runtime: Option<Arc<GuiRuntime>>,
    session_id: Option<String>,
}

impl GuiCoreSandboxPermissionResolver {
    fn refresh_shared_session_state(&self) {
        if let (Some(runtime), Some(workspace_root), Some(config_overrides)) = (
            self.runtime.as_ref(),
            self.workspace_root.as_ref(),
            self.config_overrides.as_ref(),
        ) {
            runtime.refresh_permission_session_rules_for_config(workspace_root, config_overrides);
        }
    }

    fn session_host_allowed(&self, host: &str) -> bool {
        match (self.runtime.as_ref(), self.session_id.as_deref()) {
            (Some(runtime), Some(session_id)) => {
                runtime.sandbox_session_host_allowed(session_id, host)
            }
            _ => false,
        }
    }

    fn remember_session_host(&self, host: &str) {
        if let (Some(runtime), Some(session_id)) =
            (self.runtime.as_ref(), self.session_id.as_deref())
        {
            runtime.remember_sandbox_session_host(session_id, host);
        }
    }

    fn current_policy(&self) -> Result<SandboxNetworkPolicy, poem_config::ConfigError> {
        let (Some(workspace_root), Some(config_overrides)) =
            (&self.workspace_root, &self.config_overrides)
        else {
            return Ok(self.policy.clone());
        };
        match poem_config::load_runtime_config(
            workspace_root,
            None,
            crate::query::cli_env_config_from_process(),
            config_overrides.clone(),
        ) {
            Ok(resolved) => Ok(SandboxNetworkPolicy::from_permissions_and_sandbox(
                &resolved.project.permissions,
                resolved.project.sandbox.as_ref(),
            )),
            Err(error) => {
                tracing::warn!(
                    workspace = %workspace_root.display(),
                    error = %error,
                    "failed to reload GUI sandbox settings; denying until configuration is valid"
                );
                Err(error)
            }
        }
    }
}

impl SandboxPermissionResolver for GuiCoreSandboxPermissionResolver {
    fn resolve(&self, request: &SandboxPermissionRequest) -> SandboxPermissionResponse {
        self.refresh_shared_session_state();
        let policy = match self.current_policy() {
            Ok(policy) => policy,
            Err(error) => {
                tracing::warn!(
                    request_id = %request.request_id,
                    error = %error,
                    "denying GUI sandbox permission request because settings could not be loaded"
                );
                return SandboxPermissionResponse::from_request(request, false);
            }
        };
        if let (Some(workspace), Some(overrides)) = (&self.workspace_root, &self.config_overrides)
            && let Ok(resolved) = poem_config::load_runtime_config(
                workspace,
                None,
                crate::query::cli_env_config_from_process(),
                overrides.clone(),
            )
            && let Some(preset) = sandbox_effective_preset(
                self.session_id.as_deref(),
                &resolved.project.permission_mode,
                resolved.project.sandbox.as_ref(),
            )
        {
            let preset = preset.as_str();
            if preset == "dont_ask" && !request.is_path_request() {
                return SandboxPermissionResponse::from_request(
                    request,
                    matches!(
                    policy.decide(&request.host),
                    poem_cli::sandbox_permissions::SandboxNetworkDecision::AllowPersisted
                        | poem_cli::sandbox_permissions::SandboxNetworkDecision::AllowConfigured
                ),
                );
            }
            if preset != "ask_external"
                && !request.is_path_request()
                && !matches!(
                    policy.decide(&request.host),
                    poem_cli::sandbox_permissions::SandboxNetworkDecision::DenyPersisted
                        | poem_cli::sandbox_permissions::SandboxNetworkDecision::AskPersisted
                )
            {
                return SandboxPermissionResponse::from_request(request, true);
            }
            if preset == "ask_external"
                && !request.is_path_request()
                && !matches!(
                    policy.decide(&request.host),
                    poem_cli::sandbox_permissions::SandboxNetworkDecision::DenyPersisted
                        | poem_cli::sandbox_permissions::SandboxNetworkDecision::AskPersisted
                )
            {
                let input = serde_json::json!({"host": request.host});
                let allow = self.callback.as_ref().is_some_and(|callback| {
                    callback(
                        &request.request_id,
                        "WebFetch",
                        &input,
                        None,
                        request.worker_name.as_deref(),
                    )
                    .decision
                    .allows()
                });
                return SandboxPermissionResponse::from_request(request, allow);
            }
        }
        if request.is_path_request() {
            let input = serde_json::json!({
                "path": request.path,
                "operation": request.operation,
                "reason": request.reason,
                "toolName": request.tool_name,
            });
            // File-path requests use a separate sandbox queue, so the normal
            // tool resolver never sees them. Apply the same persisted allow /
            // ask / deny rules here before considering global permission mode.
            if let (Some(workspace), Some(overrides)) =
                (&self.workspace_root, &self.config_overrides)
                && let Ok(resolved) = poem_config::load_runtime_config(
                    workspace,
                    None,
                    crate::query::cli_env_config_from_process(),
                    overrides.clone(),
                )
            {
                let tool = request.tool_name.as_deref().unwrap_or("PowerShell");
                let dont_ask = poem_cli::permission_presets::is_dont_ask_mode(
                    &resolved.project.permission_mode,
                );
                let session_level = sandbox_effective_preset(
                    self.session_id.as_deref(),
                    &resolved.project.permission_mode,
                    resolved.project.sandbox.as_ref(),
                );
                let full_access = !dont_ask && session_level.as_deref() == Some("full_access");
                if let Some(effect) = poem_permission::evaluate_permission_rules(
                    &resolved.project.permissions.allow,
                    &resolved.project.permissions.deny,
                    &resolved.project.permissions.ask,
                    tool,
                    Some(&input.to_string()),
                ) {
                    match effect {
                        poem_permission::PermissionEffect::Deny => {
                            return SandboxPermissionResponse::from_request(request, false);
                        }
                        poem_permission::PermissionEffect::Allow => {
                            return SandboxPermissionResponse::from_request(request, true);
                        }
                        poem_permission::PermissionEffect::Ask => {}
                    }
                }
                if dont_ask {
                    return SandboxPermissionResponse::from_request(request, false);
                }
                if full_access {
                    return SandboxPermissionResponse::from_request(request, true);
                }
                if session_level
                    .as_deref()
                    .is_some_and(|preset| preset != "ask_external" && preset != "dont_ask")
                {
                    return SandboxPermissionResponse::from_request(request, true);
                }
            }
            // 本会话已经同意过覆盖这个路径的目录：不再重复询问。
            if let (Some(runtime), Some(session_id), Some(path)) = (
                self.runtime.as_ref(),
                self.session_id.as_deref(),
                request.path.as_deref(),
            ) && runtime.sandbox_session_path_allowed(
                session_id,
                path,
                request.operation.as_deref().unwrap_or(""),
            ) {
                return SandboxPermissionResponse::from_request(request, true);
            }
            let decision = self
                .callback
                .as_ref()
                .map(|callback| {
                    callback(
                        &request.request_id,
                        request.tool_name.as_deref().unwrap_or("PowerShell"),
                        &input,
                        None,
                        request.worker_name.as_deref(),
                    )
                })
                .map(|resolution| resolution.decision)
                .unwrap_or(PermissionDecision::Deny);
            // 用户选了会话级放行：记住这个目录，之后同目录同类操作不再弹窗。
            if decision.allows()
                && decision.applies_session_updates()
                && let (Some(runtime), Some(session_id), Some(path)) = (
                    self.runtime.as_ref(),
                    self.session_id.as_deref(),
                    request.path.as_deref(),
                )
            {
                runtime.remember_sandbox_session_path(
                    session_id,
                    path,
                    request.operation.as_deref().unwrap_or(""),
                );
            }
            let allow = matches!(
                decision,
                PermissionDecision::AllowOnce
                    | PermissionDecision::AllowAlways
                    | PermissionDecision::AllowSession
                    | PermissionDecision::AllowPoemSession
                    | PermissionDecision::AllowGlobalPoemSession
            );
            return SandboxPermissionResponse::from_request(request, allow)
                .with_persist_to_settings(matches!(decision, PermissionDecision::AllowAlways));
        }
        let policy_decision = policy.decide(&request.host);
        if matches!(
            policy_decision,
            poem_cli::sandbox_permissions::SandboxNetworkDecision::Prompt
        ) && self.session_host_allowed(&request.host)
        {
            return SandboxPermissionResponse::from_request(request, true);
        }
        let prompt_decision = if matches!(
            policy_decision,
            poem_cli::sandbox_permissions::SandboxNetworkDecision::Prompt
                | poem_cli::sandbox_permissions::SandboxNetworkDecision::AskPersisted
        ) {
            let input = serde_json::json!({ "host": request.host });
            let decision = self
                .callback
                .as_ref()
                .map(|callback| {
                    callback(
                        &request.request_id,
                        "WebFetch",
                        &input,
                        None,
                        request.worker_name.as_deref(),
                    )
                })
                .map(|resolution| resolution.decision)
                .unwrap_or(PermissionDecision::Deny);
            if decision.allows() && decision.applies_session_updates() {
                self.remember_session_host(&request.host);
            }
            Some(decision.into())
        } else {
            None
        };
        let resolution =
            resolve_sandbox_network_permission(&policy, &request.host, prompt_decision)
                .unwrap_or_else(
                    poem_cli::sandbox_permissions::SandboxNetworkResolution::deny_prompted,
                );
        SandboxPermissionResponse::from_request(request, resolution.allow)
            .with_persist_to_settings(resolution.persist_to_settings)
    }
}

impl From<PermissionDecision> for SandboxPromptDecision {
    fn from(decision: PermissionDecision) -> Self {
        match decision {
            PermissionDecision::AllowOnce => SandboxPromptDecision::AllowOnce,
            PermissionDecision::AllowAlways => SandboxPromptDecision::AllowAlways,
            PermissionDecision::AllowSession
            | PermissionDecision::AllowPoemSession
            | PermissionDecision::AllowGlobalPoemSession
            | PermissionDecision::ApplySuggestions => {
                // The sandbox bridge has no durable in-memory session host
                // cache. These decisions still authorize the current request;
                // mapping them to Deny silently rejected valid GUI choices.
                SandboxPromptDecision::AllowOnce
            }
            PermissionDecision::Deny => SandboxPromptDecision::Deny,
        }
    }
}

struct GuiCancellationBridge {
    done: Option<std::sync::mpsc::Sender<()>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for GuiCancellationBridge {
    fn drop(&mut self) {
        self.done.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn bridge_gui_cancellation(
    api_token: ApiCancellationToken,
    core_token: CancellationToken,
    remote_token: poem_remote::RemoteCancellationToken,
) -> GuiCancellationBridge {
    let (done, receiver) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        while !api_token.is_cancelled() && !core_token.is_cancelled() {
            if receiver.recv_timeout(Duration::from_millis(50))
                != Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            {
                return;
            }
        }
        if api_token.is_cancelled() {
            if api_token.is_timed_out() {
                core_token.cancel_with(poem_core::CancelReason::Timeout);
            } else {
                core_token.cancel();
            }
            remote_token.cancel();
        }
    });
    GuiCancellationBridge {
        done: Some(done),
        worker: Some(worker),
    }
}

pub fn load_cli_context_for_gui_workspace(
    working_directory: &PathBuf,
) -> Result<CliContext, ConfigError> {
    load_cli_context_for_gui_workspace_with_overrides(working_directory, ConfigOverrides::default())
}

pub fn load_cli_context_for_gui_workspace_with_overrides(
    working_directory: &PathBuf,
    config_overrides: ConfigOverrides,
) -> Result<CliContext, ConfigError> {
    load_cli_context_for_gui_workspace_internal(working_directory, config_overrides, true)
}
/// For native recovery diagnostics only. Executable paths use the recovering loader.
pub fn load_cli_context_for_recovery_inspection(
    working_directory: &PathBuf,
) -> Result<CliContext, ConfigError> {
    load_cli_context_for_gui_workspace_internal(
        working_directory,
        ConfigOverrides::default(),
        false,
    )
}
fn load_cli_context_for_gui_workspace_internal(
    working_directory: &PathBuf,
    config_overrides: ConfigOverrides,
    recover: bool,
) -> Result<CliContext, ConfigError> {
    let env_values = process_env_values();
    let env_config = env_config_from_values(&env_values);
    // 先提取 model override（用于阻止环境变量覆盖显式 model 设置）
    let model_override = config_overrides.model.clone();
    let loaded = poem_config::load_runtime_config(
        working_directory,
        None,
        env_config,
        config_overrides.clone(),
    )?;
    poem_config::validate_runtime_config(&loaded.project)?;
    let mut context = CliContext::from_runtime_config(loaded)
        .with_runtime_config_overrides(config_overrides)
        .with_workspace_root(working_directory.clone());
    if recover {
        poem_cli::plugin::recover_pending_transactions(&mut context).map_err(|error| {
            ConfigError::InvalidField {
                field: "plugins.recovery".into(),
                reason: error.to_string(),
            }
        })?;
    }
    // 当有显式 model override 时，阻止环境变量（如 ANTHROPIC_MODEL）覆盖它
    poem_cli::runtime::apply_compat_env_to_context_config(
        &mut context,
        &env_values,
        model_override.as_deref(),
    );
    // 任何入口创建的 MCP provider 都会被缓存复用，所以默认的应用内授权运行时必须在这里统一补上。
    if context.mcp_elicitation_runtime.is_none() {
        context.mcp_elicitation_runtime = DEFAULT_MCP_ELICITATION_RUNTIME.get().cloned();
    }
    Ok(context)
}

static DEFAULT_MCP_ELICITATION_RUNTIME: std::sync::OnceLock<poem_mcp::SharedMcpElicitationRuntime> =
    std::sync::OnceLock::new();

/// 宿主启动时登记一次：之后所有 GUI 入口加载的上下文都带有应用内授权弹窗。
pub fn set_default_mcp_elicitation_runtime(runtime: poem_mcp::SharedMcpElicitationRuntime) {
    let _ = DEFAULT_MCP_ELICITATION_RUNTIME.set(runtime);
}

pub fn cli_env_config_from_process() -> EnvConfig {
    env_config_from_values(&process_env_values())
}

fn env_config_from_values(values: &std::collections::BTreeMap<String, String>) -> EnvConfig {
    EnvConfig::from_map(values)
}

fn process_env_values() -> std::collections::BTreeMap<String, String> {
    std::env::vars().collect()
}

fn events_to_api_response(events: &[QueryEvent]) -> crate::api::ApiCallResponse {
    let mut content = String::new();
    let mut message = None;
    let mut tool_results = Vec::new();
    let mut tool_names = std::collections::HashMap::new();
    for event in events {
        match event {
            QueryEvent::ToolStarted { tool_use } => {
                tool_names.insert(tool_use.id.as_str(), tool_use.name.as_str());
            }
            QueryEvent::Message { message } => {
                for block in &message.content {
                    if let ContentBlock::ToolUse { id, name, .. } = block {
                        tool_names.entry(id.as_str()).or_insert(name.as_str());
                    }
                }
            }
            _ => {}
        }
    }

    for event in events {
        match event {
            QueryEvent::AssistantDelta { text } => content.push_str(text),
            QueryEvent::Message { message: next } => {
                if next.role == MessageRole::Assistant {
                    message = Some(next.clone());
                    let text = next.text_content();
                    if !text.is_empty() {
                        content = text;
                    }
                }
            }
            QueryEvent::ToolFinished { result } => {
                tool_results.push(ExecutedToolResult {
                    tool_use_id: result.tool_use_id.as_str().to_string(),
                    tool_name: tool_names
                        .get(result.tool_use_id.as_str())
                        .copied()
                        .unwrap_or("unknown")
                        .to_string(),
                    content: result.content.clone(),
                    is_error: result.is_error,
                });
            }
            _ => {}
        }
    }

    let message = message.unwrap_or_else(|| Message {
        role: MessageRole::Assistant,
        content: vec![ContentBlock::Text {
            text: content.clone(),
        }],
        cache_control: None,
        is_meta: false,
        skill_context: Vec::new(),
    });

    crate::api::ApiCallResponse {
        content,
        message,
        tool_results,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::permission::PermissionDecision;
    use poem_config::PermissionsConfig;
    use poem_protocol::ToolUseId;
    use std::sync::Mutex;

    #[test]
    fn shared_query_error_preserves_cancellation_without_hiding_failures() {
        assert_eq!(
            shared_query_error(poem_cli::CliError::Cancelled),
            t("gui.queryCancelled")
        );
        for error in [
            poem_cli::CliError::TimedOut,
            poem_cli::CliError::Config {
                reason: "invalid provider".into(),
            },
        ] {
            assert_eq!(shared_query_error(error.clone()), error.to_string());
            assert_ne!(shared_query_error(error), t("gui.queryCancelled"));
        }
    }

    #[test]
    fn cancellation_bridge_preserves_timeout_reason_and_stops_after_completion() {
        for timed_out in [false, true] {
            let api = ApiCancellationToken::new();
            let core = CancellationToken::new();
            let remote = poem_remote::RemoteCancellationToken::new();
            if timed_out {
                api.cancel_timed_out();
            } else {
                api.cancel();
            }
            let bridge = bridge_gui_cancellation(api, core.clone(), remote.clone());
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !remote.is_cancelled() && std::time::Instant::now() < deadline {
                std::thread::yield_now();
            }
            assert!(core.is_cancelled());
            assert!(remote.is_cancelled());
            assert_eq!(
                core.cancel_reason(),
                Some(if timed_out {
                    poem_core::CancelReason::Timeout
                } else {
                    poem_core::CancelReason::User
                })
            );
            drop(bridge);
        }
        let api = ApiCancellationToken::new();
        let core = CancellationToken::new();
        let remote = poem_remote::RemoteCancellationToken::new();
        drop(bridge_gui_cancellation(
            api.clone(),
            core.clone(),
            remote.clone(),
        ));
        api.cancel();
        assert!(!core.is_cancelled());
        assert!(!remote.is_cancelled());
    }

    #[test]
    fn tool_history_response_preserves_names_by_call_id() {
        let calls = ["ListAgentChannels", "Edit"]
            .map(|name| ToolUse::new(ToolUseId::generated(), name, "{}").unwrap());
        let fallback_id = ToolUseId::generated();
        let orphan_id = ToolUseId::generated();
        let events = vec![
            QueryEvent::ToolStarted {
                tool_use: calls[0].clone(),
            },
            QueryEvent::ToolStarted {
                tool_use: calls[1].clone(),
            },
            QueryEvent::ToolFinished {
                result: poem_protocol::ToolResult::new(calls[1].id.clone(), "edited", false),
            },
            QueryEvent::ToolFinished {
                result: poem_protocol::ToolResult::new(calls[0].id.clone(), "channels", false),
            },
            QueryEvent::Message {
                message: Message::new(
                    MessageRole::Assistant,
                    vec![ContentBlock::ToolUse {
                        id: fallback_id.clone(),
                        name: "Write".into(),
                        input_json: "{}".into(),
                    }],
                ),
            },
            QueryEvent::ToolFinished {
                result: poem_protocol::ToolResult::new(fallback_id, "written", false),
            },
            QueryEvent::ToolFinished {
                result: poem_protocol::ToolResult::new(orphan_id, "orphan", false),
            },
        ];
        let response = events_to_api_response(&events);
        assert_eq!(
            response
                .tool_results
                .iter()
                .map(|tool| tool.tool_name.as_str())
                .collect::<Vec<_>>(),
            ["Edit", "ListAgentChannels", "Write", "unknown"]
        );
    }

    fn sandbox_path_resolver(
        root: &std::path::Path,
        callback_count: Arc<std::sync::atomic::AtomicUsize>,
    ) -> GuiCoreSandboxPermissionResolver {
        let settings = root.join(".poem/settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        GuiCoreSandboxPermissionResolver {
            policy: SandboxNetworkPolicy::default(),
            callback: Some(Arc::new(move |_, _, _, _, _| {
                callback_count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::Deny.into()
            })),
            workspace_root: Some(root.to_path_buf()),
            config_overrides: Some(ConfigOverrides {
                setting_sources: Some(vec![poem_config::SettingSource::Project]),
                // 这些用例验证的是权限机制本身，项目级 settings 视为已信任。
                trust_project_settings: Some(true),
                ..ConfigOverrides::default()
            }),
            runtime: None,
            session_id: None,
        }
    }

    #[test]
    fn full_access_permission_modes_skip_duplicate_gui_path_approval() {
        let root =
            std::env::temp_dir().join(format!("poem-gui-full-access-{}", uuid::Uuid::new_v4()));
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let resolver = sandbox_path_resolver(&root, callback_count.clone());
        for mode in ["bypassPermissions", "allow", "yolo"] {
            std::fs::write(
                root.join(".poem/settings.json"),
                serde_json::json!({"permissionMode":mode}).to_string(),
            )
            .unwrap();
            let response = resolver.resolve(&SandboxPermissionRequest::for_path(
                "path",
                "Read",
                "D:/outside/file.txt",
                "read",
            ));
            assert!(
                response.allow,
                "mode {mode} should not open a second path approval prompt"
            );
        }
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 0);

        // The GUI preset must apply to the separate sandbox path queue too.
        // 档位是仅用户级字段（工作区里写它会被忽略），而改进程级的 POEM_CONFIG_DIR 会干扰并行的
        // 其它测试，所以这里用会话级覆盖（进程内、不落盘）验证“档位同样作用于沙箱路径队列”。
        let session = "sandbox-path-preset-session";
        crate::runtime::set_session_permission_override(
            session,
            Some(crate::runtime::SessionPermissionOverride {
                level: "full_access".into(),
                preset_id: "full_access".into(),
            }),
        );
        let mut resolver = resolver;
        resolver.session_id = Some(session.to_string());
        std::fs::write(
            root.join(".poem/settings.json"),
            serde_json::json!({"permissions":{"allow":[],"ask":[],"deny":[]}}).to_string(),
        )
        .unwrap();
        let response = resolver.resolve(&SandboxPermissionRequest::for_path(
            "path-preset",
            "Read",
            "D:/outside/file.txt",
            "read",
        ));
        crate::runtime::set_session_permission_override(session, None);
        assert!(
            response.allow,
            "full_access preset should authorize sandbox paths"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn explicit_deny_rules_still_win_over_full_access_path_preset() {
        let root = std::env::temp_dir().join(format!(
            "poem-gui-full-access-deny-{}",
            uuid::Uuid::new_v4()
        ));
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let resolver = sandbox_path_resolver(&root, callback_count);
        std::fs::write(
            root.join(".poem/settings.json"),
            serde_json::json!({"sandbox":{"permissionPreset":"full_access"},"permissions":{"allow":[],"ask":[],"deny":["Read"]}}).to_string(),
        ).unwrap();
        let response = resolver.resolve(&SandboxPermissionRequest::for_path(
            "path-deny",
            "Read",
            "D:/outside/file.txt",
            "read",
        ));
        assert!(
            !response.allow,
            "explicit deny should override full access preset"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn ask_permission_mode_still_uses_gui_path_approval() {
        let root = std::env::temp_dir().join(format!("poem-gui-ask-path-{}", uuid::Uuid::new_v4()));
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let resolver = sandbox_path_resolver(&root, callback_count.clone());
        std::fs::write(
            root.join(".poem/settings.json"),
            r#"{"permissionMode":"ask"}"#,
        )
        .unwrap();
        let response = resolver.resolve(&SandboxPermissionRequest::for_path(
            "path",
            "Read",
            "D:/outside/file.txt",
            "read",
        ));
        assert!(!response.allow);
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    fn test_permission_resolver(
        callback: Option<PermissionDecisionCallback>,
        rules: Arc<Mutex<std::collections::HashMap<String, Vec<PermissionRuleValue>>>>,
        session_id: String,
    ) -> GuiCorePermissionResolver {
        GuiCorePermissionResolver::new(
            callback,
            rules,
            session_id,
            PathBuf::from("D:/workspace"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        )
    }

    fn sandbox_response_for_decision(decision: PermissionDecision) -> SandboxPermissionResponse {
        let resolver = GuiCoreSandboxPermissionResolver {
            policy: SandboxNetworkPolicy::from_permissions_and_sandbox(
                &PermissionsConfig::default(),
                None,
            ),
            callback: Some(Arc::new(move |_, _, _, _, _| decision.into())),
            workspace_root: None,
            config_overrides: None,
            runtime: None,
            session_id: None,
        };
        resolver.resolve(&SandboxPermissionRequest::new(
            "sandbox-test",
            "example.com",
        ))
    }

    #[test]
    fn gui_sandbox_callback_allow_once_does_not_persist_like_tui() {
        let response = sandbox_response_for_decision(PermissionDecision::AllowOnce);

        assert!(response.allow);
        assert!(!response.persist_to_settings);
    }

    #[test]
    fn gui_sandbox_callback_session_allow_authorizes_current_request() {
        let response = sandbox_response_for_decision(PermissionDecision::AllowSession);

        assert!(response.allow);
        assert!(!response.persist_to_settings);
    }

    #[test]
    fn gui_sandbox_session_allow_is_reused_scoped_and_revoked_on_config_change() {
        let root =
            std::env::temp_dir().join(format!("poem-gui-sandbox-session-{}", uuid::Uuid::new_v4()));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let settings = poem_dir.join("settings.json");
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":[],"ask":[]}}"#,
        )
        .unwrap();

        let overrides = ConfigOverrides {
            setting_sources: Some(vec![poem_config::SettingSource::Project]),
            ..ConfigOverrides::default()
        };
        let runtime = Arc::new(GuiRuntime::new(Some(root.to_string_lossy().to_string())));
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let callback_count_for_resolver = callback_count.clone();
        let resolver = GuiCoreSandboxPermissionResolver {
            policy: SandboxNetworkPolicy::default(),
            callback: Some(Arc::new(move |_, _, _, _, _| {
                callback_count_for_resolver.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowSession.into()
            })),
            workspace_root: Some(root.clone()),
            config_overrides: Some(overrides.clone()),
            runtime: Some(runtime.clone()),
            session_id: Some("sandbox-session-a".to_string()),
        };
        let request = |id: &str| SandboxPermissionRequest::new(id, "API.EXAMPLE.COM");

        assert!(resolver.resolve(&request("sandbox-session-first")).allow);
        assert!(resolver.resolve(&request("sandbox-session-reuse")).allow);
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 1);

        let other_session_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let other_session_count_for_resolver = other_session_count.clone();
        let other_session = GuiCoreSandboxPermissionResolver {
            policy: SandboxNetworkPolicy::default(),
            callback: Some(Arc::new(move |_, _, _, _, _| {
                other_session_count_for_resolver.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::Deny.into()
            })),
            workspace_root: Some(root.clone()),
            config_overrides: Some(overrides.clone()),
            runtime: Some(runtime.clone()),
            session_id: Some("sandbox-session-b".to_string()),
        };
        assert!(
            !other_session
                .resolve(&request("sandbox-other-session"))
                .allow
        );
        assert_eq!(
            other_session_count.load(std::sync::atomic::Ordering::SeqCst),
            1
        );

        std::fs::write(&settings, "{\"permissions\":").unwrap();
        assert!(!resolver.resolve(&request("sandbox-session-corrupt")).allow);

        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":[],"ask":[]}}"#,
        )
        .unwrap();
        assert!(resolver.resolve(&request("sandbox-session-repaired")).allow);
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 2);

        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":["WebFetch(domain:api.example.com)"],"ask":[]}}"#,
        )
        .unwrap();
        assert!(!resolver.resolve(&request("sandbox-session-denied")).allow);
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 2);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn gui_sandbox_callback_always_allow_persists_like_tui() {
        let response = sandbox_response_for_decision(PermissionDecision::AllowAlways);

        assert!(response.allow);
        assert!(response.persist_to_settings);
    }

    #[test]
    fn gui_sandbox_callback_deny_does_not_persist() {
        let response = sandbox_response_for_decision(PermissionDecision::Deny);

        assert!(!response.allow);
        assert!(!response.persist_to_settings);
    }

    #[test]
    fn gui_sandbox_callback_preserves_real_request_id() {
        let observed = Arc::new(Mutex::new(String::new()));
        let observed_for_callback = observed.clone();
        let resolver = GuiCoreSandboxPermissionResolver {
            policy: SandboxNetworkPolicy::from_permissions_and_sandbox(
                &PermissionsConfig::default(),
                None,
            ),
            callback: Some(Arc::new(move |request_id, _, _, _, _| {
                *observed_for_callback.lock().unwrap() = request_id.to_string();
                PermissionDecision::AllowOnce.into()
            })),
            workspace_root: None,
            config_overrides: None,
            runtime: None,
            session_id: None,
        };

        let response = resolver.resolve(&SandboxPermissionRequest::new(
            "sandbox-concurrent-request-42",
            "example.com",
        ));

        assert_eq!(response.request_id, "sandbox-concurrent-request-42");
        assert_eq!(
            observed.lock().unwrap().as_str(),
            "sandbox-concurrent-request-42"
        );
    }

    #[test]
    fn gui_permission_callback_reads_legacy_tool_input_suggestions_like_tui() {
        let captured_updates = Arc::new(Mutex::new(None::<String>));
        let captured_updates_for_callback = captured_updates.clone();
        let resolver = test_permission_resolver(
            Some(Arc::new(move |_, _, _, permission_updates_json, _| {
                *captured_updates_for_callback.lock().unwrap() =
                    permission_updates_json.map(str::to_string);
                PermissionDecision::AllowOnce.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-permission-suggestions".to_string(),
        );
        let request = PermissionRequest::new(
            SessionId::new("gui-permission-suggestions").unwrap(),
            ToolUseId::new("tool-permission-suggestions").unwrap(),
            "Bash",
            "shell command needs approval",
        )
        .with_tool_input_json(
            serde_json::json!({
                "command": "npm install vite",
                "suggestions": [
                    {
                        "type": "addRules",
                        "rules": [
                            { "toolName": "Bash", "ruleContent": "npm install vite" }
                        ],
                        "behavior": "allow",
                        "destination": "userSettings"
                    }
                ]
            })
            .to_string(),
        );

        let response = resolver.resolve(&request, &PermissionBehavior::Ask);

        assert_eq!(response.behavior, PermissionBehavior::Allow);
        let updates = captured_updates.lock().unwrap().clone().unwrap();
        assert!(updates.contains("\"type\":\"addRules\""));
        assert!(updates.contains("\"toolName\":\"Bash\""));
    }

    /// 工具权限路径：同一目录下 Windows 路径的大小写、斜杠写法不同，不能被当成不同目录而重复询问。
    #[test]
    fn session_directory_rules_match_across_case_and_slash_styles_on_windows() {
        let covers = |allowed: &str, requested: &str| {
            permission_rule_covers(
                &PermissionRuleValue::tool_content("Write".to_string(), format!("{allowed}/**")),
                &PermissionRuleValue::tool_content("Write".to_string(), format!("{requested}/**")),
            )
        };
        assert!(covers("D:/work/dir", "D:/work/dir"));
        assert!(covers("D:/work/dir", "D:/work/dir/sub"));
        assert!(
            !covers("D:/work/dir", "D:/work/dir2"),
            "前缀必须在目录边界上"
        );
        assert!(
            !covers("D:/work/dir/sub", "D:/work/dir"),
            "子目录授权不覆盖父目录"
        );
        if cfg!(windows) {
            assert!(
                covers("D:/work/dir", "d:/WORK/Dir/sub"),
                "Windows 路径不区分大小写"
            );
        } else {
            assert!(!covers("/work/dir", "/WORK/dir"), "类 Unix 路径区分大小写");
        }
        // 含 .. 的目录不能借已有授权绕过范围。
        assert!(!covers("D:/work/dir", "D:/work/dir/../secret"));
    }

    fn path_request(id: &str, path: &str, operation: &str) -> SandboxPermissionRequest {
        SandboxPermissionRequest::for_path(id, "Read", path, operation)
    }

    /// 沙箱路径请求：用户选“本次会话允许”后，同一目录下同类操作不再弹窗；
    /// 读授权不放行写；别的会话、别的目录、含 `..` 的路径都不受影响。
    #[test]
    fn sandbox_path_session_approval_is_remembered_per_directory_and_operation() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Arc::new(crate::runtime::GuiRuntime::new(Some(
            dir.path().to_string_lossy().into_owned(),
        )));
        let prompts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = prompts.clone();
        let make = |session: &str| GuiCoreSandboxPermissionResolver {
            policy: SandboxNetworkPolicy::default(),
            callback: Some(Arc::new({
                let counter = counter.clone();
                move |_, _, _, _, _| {
                    counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    PermissionDecision::AllowSession.into()
                }
            })),
            workspace_root: None,
            config_overrides: None,
            runtime: Some(runtime.clone()),
            session_id: Some(session.to_string()),
        };
        let a = make("path-session-a");
        let n = || prompts.load(std::sync::atomic::Ordering::SeqCst);

        assert!(
            a.resolve(&path_request("p1", "D:/outside/dir/one.txt", "read"))
                .allow
        );
        assert_eq!(n(), 1, "第一次要询问");
        // 同目录、同类操作：不再询问（大小写与斜杠写法不同也算同一目录）。
        assert!(
            a.resolve(&path_request("p2", "D:\\Outside\\Dir\\two.txt", "read"))
                .allow
        );
        assert!(
            a.resolve(&path_request("p3", "D:/outside/dir/sub/three.txt", "read"))
                .allow
        );
        assert_eq!(n(), 1, "同目录读操作不应再询问");
        // 读授权不放行写。
        assert!(
            a.resolve(&path_request("p4", "D:/outside/dir/one.txt", "write"))
                .allow
        );
        assert_eq!(n(), 2, "写操作需要单独询问");
        // 写授权之后读也不再问。
        assert!(
            a.resolve(&path_request("p5", "D:/outside/dir/four.txt", "read"))
                .allow
        );
        assert_eq!(n(), 2);
        // 别的目录要询问；含 .. 的路径不能借已有授权绕过。
        assert!(
            a.resolve(&path_request("p6", "D:/other/place/x.txt", "read"))
                .allow
        );
        assert_eq!(n(), 3);
        assert!(
            a.resolve(&path_request(
                "p7",
                "D:/outside/dir/../secret/x.txt",
                "read"
            ))
            .allow
        );
        assert_eq!(n(), 4, ".. 路径必须重新询问");
        // 别的会话互不影响。
        let b = make("path-session-b");
        assert!(
            b.resolve(&path_request("p8", "D:/outside/dir/one.txt", "read"))
                .allow
        );
        assert_eq!(n(), 5);
    }

    #[test]
    fn sandbox_path_allow_once_is_not_remembered() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = Arc::new(crate::runtime::GuiRuntime::new(Some(
            dir.path().to_string_lossy().into_owned(),
        )));
        let prompts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = prompts.clone();
        let resolver = GuiCoreSandboxPermissionResolver {
            policy: SandboxNetworkPolicy::default(),
            callback: Some(Arc::new(move |_, _, _, _, _| {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowOnce.into()
            })),
            workspace_root: None,
            config_overrides: None,
            runtime: Some(runtime),
            session_id: Some("once-session".into()),
        };
        resolver.resolve(&path_request("o1", "D:/outside/dir/a.txt", "read"));
        resolver.resolve(&path_request("o2", "D:/outside/dir/b.txt", "read"));
        assert_eq!(
            prompts.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "仅本次允许不应被记住"
        );
    }

    #[test]
    fn preset_path_does_not_reprompt_after_session_approval() {
        let session = "preset-session-reprompt";
        crate::runtime::set_session_permission_override(
            session,
            Some(crate::runtime::SessionPermissionOverride {
                level: "risk_only".into(),
                preset_id: "risk_only".into(),
            }),
        );
        let prompts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = prompts.clone();
        let resolver = GuiCorePermissionResolver::new(
            Some(Arc::new(move |_, _, _, _, _| {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowSession.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            session.to_string(),
            PathBuf::from("D:/workspace"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let request = |id: &str, command: &str| {
            PermissionRequest::new(
                SessionId::new(session).unwrap(),
                ToolUseId::new(id).unwrap(),
                "Bash",
                "needs approval",
            )
            .with_tool_input_json(serde_json::json!({ "command": command }).to_string())
        };
        // python 在 risk_only 下属于风险命令 => 第一次询问。
        let first = resolver.resolve(&request("t1", "python build.py"), &PermissionBehavior::Ask);
        assert_eq!(first.behavior, PermissionBehavior::Allow);
        assert_eq!(prompts.load(std::sync::atomic::Ordering::SeqCst), 1);
        // 同一条命令再次出现：本会话已同意，不再询问。
        let again = resolver.resolve(&request("t2", "python build.py"), &PermissionBehavior::Ask);
        assert_eq!(again.behavior, PermissionBehavior::Allow);
        assert_eq!(prompts.load(std::sync::atomic::Ordering::SeqCst), 1);
        // 不同的风险命令仍然要问。
        resolver.resolve(&request("t3", "python other.py"), &PermissionBehavior::Ask);
        assert_eq!(prompts.load(std::sync::atomic::Ordering::SeqCst), 2);
        crate::runtime::set_session_permission_override(session, None);
    }

    #[test]
    fn gui_saved_allow_rule_applies_even_when_fallback_is_ask() {
        let resolver = GuiCorePermissionResolver::new(
            None,
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-saved-allow".to_string(),
            PathBuf::from("D:/workspace"),
            vec!["Bash(npm:*)".to_string()],
            Vec::new(),
            Vec::new(),
        );
        let request = PermissionRequest::new(
            SessionId::new("gui-saved-allow").unwrap(),
            ToolUseId::new("tool-saved-allow").unwrap(),
            "Bash",
            "npm install vite",
        )
        .with_tool_input_json(serde_json::json!({"command":"npm install vite"}).to_string());
        assert_eq!(
            resolver
                .resolve(&request, &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );
    }

    #[test]
    fn gui_saved_deny_rule_applies_even_when_fallback_is_allow() {
        let resolver = GuiCorePermissionResolver::new(
            None,
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-saved-deny".to_string(),
            PathBuf::from("D:/workspace"),
            Vec::new(),
            vec!["Bash(rm:*)".to_string()],
            Vec::new(),
        );
        let request = PermissionRequest::new(
            SessionId::new("gui-saved-deny").unwrap(),
            ToolUseId::new("tool-saved-deny").unwrap(),
            "Bash",
            "rm -rf build",
        )
        .with_tool_input_json(serde_json::json!({"command":"rm -rf build"}).to_string());
        assert_eq!(
            resolver
                .resolve(&request, &PermissionBehavior::Allow)
                .behavior,
            PermissionBehavior::Deny
        );
    }

    #[test]
    fn gui_saved_ask_rule_forces_callback_when_fallback_is_allow() {
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = callback_count.clone();
        let resolver = GuiCorePermissionResolver::new(
            Some(Arc::new(move |_, _, _, _, _| {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowOnce.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-saved-ask".to_string(),
            PathBuf::from("D:/workspace"),
            Vec::new(),
            Vec::new(),
            vec!["Bash(git push:*)".to_string()],
        );
        let request = PermissionRequest::new(
            SessionId::new("gui-saved-ask").unwrap(),
            ToolUseId::new("tool-saved-ask").unwrap(),
            "Bash",
            "git push origin main",
        )
        .with_tool_input_json(serde_json::json!({"command":"git push origin main"}).to_string());
        assert_eq!(
            resolver
                .resolve(&request, &PermissionBehavior::Allow)
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn gui_permission_presets_change_during_the_same_query_and_keep_denies() {
        let root = std::env::temp_dir().join(format!("preset-live-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join(".poem")).unwrap();
        let settings = root.join(".poem/settings.json");
        let resolver = GuiCorePermissionResolver::new_with_overrides(
            None,
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "preset-live".into(),
            root.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            ConfigOverrides::default(),
            true,
        );
        let request = PermissionRequest::new(
            SessionId::new("preset-live").unwrap(),
            ToolUseId::new("preset-live-call").unwrap(),
            "Write",
            "external edit",
        )
        .with_tool_input_json(
            serde_json::json!({"file_path": std::env::temp_dir().join("external-file.txt")})
                .to_string(),
        );
        for (preset, deny, expected) in [
            ("full_access", false, PermissionBehavior::Allow),
            ("ask_external", false, PermissionBehavior::Deny),
            ("risk_only", false, PermissionBehavior::Allow),
            ("full_access", true, PermissionBehavior::Deny),
        ] {
            std::fs::write(&settings, serde_json::json!({"sandbox":{"permissionPreset":preset,"enabled":false},"permissions":{"allow":[],"ask":[],"deny":if deny {vec!["Write"]} else {vec![]}}}).to_string()).unwrap();
            poem_config::clear_global_cache();
            assert_eq!(
                resolver
                    .resolve(&request, &PermissionBehavior::Ask)
                    .behavior,
                expected,
                "{preset}, deny={deny}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn gui_dont_ask_denies_without_invoking_callback_even_with_full_access_preset() {
        let root = std::env::temp_dir().join(format!("dont-ask-audit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join(".poem")).unwrap();
        std::fs::write(root.join(".poem/settings.json"), serde_json::json!({
            "permissionMode":"dontAsk", "sandbox":{"permissionPreset":"full_access"},
            "permissions":{"allow":["AllowedAuditTool"],"ask":["AskedAuditTool"],"deny":["DeniedAuditTool"]}
        }).to_string()).unwrap();
        let callback: PermissionDecisionCallback =
            Arc::new(|_, _, _, _, _| panic!("dontAsk must never prompt"));
        let resolver = GuiCorePermissionResolver::new_with_overrides(
            Some(callback),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "dont-ask-audit".into(),
            root.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            ConfigOverrides {
                trust_project_settings: Some(true),
                ..ConfigOverrides::default()
            },
            true,
        );
        for (tool, expected) in [
            ("AllowedAuditTool", PermissionBehavior::Allow),
            ("AskedAuditTool", PermissionBehavior::Deny),
            ("DeniedAuditTool", PermissionBehavior::Deny),
            ("UnknownAuditTool", PermissionBehavior::Deny),
        ] {
            let request = PermissionRequest::new(
                SessionId::new("dont-ask-audit").unwrap(),
                ToolUseId::new(format!("call-{tool}")).unwrap(),
                tool,
                "test",
            );
            assert_eq!(
                resolver
                    .resolve(&request, &PermissionBehavior::Ask)
                    .behavior,
                expected
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn gui_permission_resolver_reloads_project_settings_and_fails_closed() {
        let root = std::env::temp_dir().join(format!(
            "poem-gui-permission-refresh-{}",
            uuid::Uuid::new_v4()
        ));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let settings = poem_dir.join("settings.json");
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":["DynamicToolX(run:*)"],"deny":[],"ask":[]}}"#,
        )
        .unwrap();

        let resolver = GuiCorePermissionResolver::new_with_overrides(
            None,
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-refresh-session".to_string(),
            root.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            ConfigOverrides {
                trust_project_settings: Some(true),
                ..ConfigOverrides::default()
            },
            true,
        );
        let request = |id: &str| {
            PermissionRequest::new(
                SessionId::new("gui-refresh-session").unwrap(),
                ToolUseId::new(id).unwrap(),
                "DynamicToolX",
                "dynamic permission test",
            )
            .with_tool_input_json(serde_json::json!({ "command": "run:task" }).to_string())
        };

        assert_eq!(
            resolver
                .resolve(&request("gui-refresh-allow"), &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );

        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":["DynamicToolX(run:*)"],"ask":[]}}"#,
        )
        .unwrap();
        assert_eq!(
            resolver
                .resolve(&request("gui-refresh-deny"), &PermissionBehavior::Allow)
                .behavior,
            PermissionBehavior::Deny
        );

        std::fs::write(&settings, "{\"permissions\":").unwrap();
        let corrupted = resolver.resolve(&request("gui-refresh-corrupt"), &PermissionBehavior::Ask);
        assert_eq!(corrupted.behavior, PermissionBehavior::Deny);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn gui_external_permission_edit_revokes_session_grant_before_next_request() {
        let root = std::env::temp_dir().join(format!(
            "poem-gui-permission-session-refresh-{}",
            uuid::Uuid::new_v4()
        ));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let settings = poem_dir.join("settings.json");
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":[],"ask":[]}}"#,
        )
        .unwrap();

        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let callback_count_for_resolver = callback_count.clone();
        let rules = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let resolver = GuiCorePermissionResolver::new_with_overrides(
            Some(Arc::new(move |_, _, _, _, _| {
                callback_count_for_resolver.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowSession.into()
            })),
            rules,
            "gui-external-session".to_string(),
            root.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            ConfigOverrides {
                setting_sources: Some(vec![poem_config::SettingSource::Project]),
                ..ConfigOverrides::default()
            },
            true,
        );
        let request = |id: &str| {
            PermissionRequest::new(
                SessionId::new("gui-external-session").unwrap(),
                ToolUseId::new(id).unwrap(),
                "Read",
                "read a source file",
            )
            .with_tool_input_json(serde_json::json!({ "file_path": "src/main.rs" }).to_string())
        };

        assert_eq!(
            resolver
                .resolve(&request("gui-session-first"), &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(
            resolver
                .resolve(&request("gui-session-reuse"), &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 1);

        // This edit is performed outside the GUI process. The next request
        // must observe it and revoke the old AllowSession grant first.
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":["Read(src/**)"],"ask":[]}}"#,
        )
        .unwrap();
        assert_eq!(
            resolver
                .resolve(&request("gui-external-deny"), &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Deny
        );

        // Removing deny and adding ask must cause a fresh interactive request;
        // the previous session grant cannot silently authorize it.
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":[],"ask":["Read(src/**)"]}}"#,
        )
        .unwrap();
        assert_eq!(
            resolver
                .resolve(&request("gui-external-ask"), &PermissionBehavior::Allow)
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn gui_invalid_permission_config_revokes_session_grant_without_resurrection() {
        let root = std::env::temp_dir().join(format!(
            "poem-gui-permission-invalid-session-{}",
            uuid::Uuid::new_v4()
        ));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let settings = poem_dir.join("settings.json");
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":[],"ask":[]}}"#,
        )
        .unwrap();

        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let callback_count_for_resolver = callback_count.clone();
        let resolver = GuiCorePermissionResolver::new_with_overrides(
            Some(Arc::new(move |_, _, _, _, _| {
                callback_count_for_resolver.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowSession.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-invalid-session".to_string(),
            root.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            ConfigOverrides {
                setting_sources: Some(vec![poem_config::SettingSource::Project]),
                ..ConfigOverrides::default()
            },
            true,
        );
        let request = |id: &str| {
            PermissionRequest::new(
                SessionId::new("gui-invalid-session").unwrap(),
                ToolUseId::new(id).unwrap(),
                "Read",
                "read a source file",
            )
            .with_tool_input_json(serde_json::json!({ "file_path": "src/main.rs" }).to_string())
        };

        assert_eq!(
            resolver
                .resolve(&request("invalid-session-first"), &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(
            resolver
                .resolve(&request("invalid-session-reuse"), &PermissionBehavior::Ask)
                .message
                .as_deref(),
            Some("gui session permission rule matched")
        );
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 1);

        std::fs::write(&settings, "{\"permissions\":").unwrap();
        assert_eq!(
            resolver
                .resolve(
                    &request("invalid-session-corrupt"),
                    &PermissionBehavior::Ask
                )
                .behavior,
            PermissionBehavior::Deny
        );

        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":[],"ask":[]}}"#,
        )
        .unwrap();
        assert_eq!(
            resolver
                .resolve(
                    &request("invalid-session-repaired"),
                    &PermissionBehavior::Ask
                )
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 2);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn gui_sandbox_resolver_reloads_allowed_domains_and_ask_rules() {
        let root =
            std::env::temp_dir().join(format!("poem-gui-sandbox-refresh-{}", uuid::Uuid::new_v4()));
        let poem_dir = root.join(".poem");
        std::fs::create_dir_all(&poem_dir).unwrap();
        let settings = poem_dir.join("settings.json");
        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":[],"ask":[]},"sandbox":{"network":{"allowedDomains":["api.dynamic.example"]}}}"#,
        )
        .unwrap();
        let resolver = GuiCoreSandboxPermissionResolver {
            policy: SandboxNetworkPolicy::default(),
            callback: Some(Arc::new(|_, _, _, _, _| PermissionDecision::Deny.into())),
            workspace_root: Some(root.clone()),
            config_overrides: Some(ConfigOverrides::default()),
            runtime: None,
            session_id: None,
        };
        let allowed = resolver.resolve(&SandboxPermissionRequest::new(
            "gui-sandbox-dynamic-allow",
            "API.DYNAMIC.EXAMPLE",
        ));
        assert!(allowed.allow);
        assert!(!allowed.persist_to_settings);

        std::fs::write(
            &settings,
            r#"{"permissions":{"allow":[],"deny":[],"ask":["WebFetch(domain:api.dynamic.example)"]},"sandbox":{"network":{"allowedDomains":["api.dynamic.example"]}}}"#,
        )
        .unwrap();
        let asked = resolver.resolve(&SandboxPermissionRequest::new(
            "gui-sandbox-dynamic-ask",
            "api.dynamic.example",
        ));
        assert!(!asked.allow);
        assert!(!asked.persist_to_settings);

        std::fs::write(&settings, "{\"sandbox\":").unwrap();
        let corrupted = resolver.resolve(&SandboxPermissionRequest::new(
            "gui-sandbox-dynamic-corrupt",
            "other.dynamic.example",
        ));
        assert!(!corrupted.allow);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn gui_permission_callback_receives_subagent_worker_name() {
        let captured_worker = Arc::new(Mutex::new(None::<String>));
        let captured_worker_for_callback = captured_worker.clone();
        let resolver = test_permission_resolver(
            Some(Arc::new(move |_, _, _, _, worker_name| {
                *captured_worker_for_callback.lock().unwrap() = worker_name.map(str::to_string);
                PermissionDecision::AllowOnce.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-worker-source".to_string(),
        );
        let request = PermissionRequest::new(
            SessionId::new("gui-worker-source").unwrap(),
            ToolUseId::new("tool-worker-source").unwrap(),
            "Bash",
            "worker command needs approval",
        )
        .with_worker_name("reviewer-agent");

        let response = resolver.resolve(&request, &PermissionBehavior::Ask);

        assert_eq!(response.behavior, PermissionBehavior::Allow);
        assert_eq!(
            captured_worker.lock().unwrap().as_deref(),
            Some("reviewer-agent")
        );
    }

    #[test]
    fn gui_session_permission_reuses_only_identical_canonical_rules() {
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let callback_count_for_resolver = callback_count.clone();
        let resolver = test_permission_resolver(
            Some(Arc::new(move |_, _, _, _, _| {
                callback_count_for_resolver.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::ApplySuggestions.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-session-rules".to_string(),
        );
        let request = |tool_use_id: &str, rule_content: &str| {
            PermissionRequest::new(
                SessionId::new("gui-session-rules").unwrap(),
                ToolUseId::new(tool_use_id).unwrap(),
                "Bash",
                "shell command needs approval",
            )
            .with_tool_input_json(serde_json::json!({ "command": rule_content }).to_string())
            .with_permission_updates_json(
                serde_json::json!([{
                    "type": "addRules",
                    "rules": [{ "toolName": "Bash", "ruleContent": rule_content }],
                    "behavior": "allow",
                    "destination": "session"
                }])
                .to_string(),
            )
        };

        assert_eq!(
            resolver
                .resolve(&request("bash-first", "npm:*"), &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(
            resolver
                .resolve(&request("bash-second", "npm:*"), &PermissionBehavior::Ask)
                .message
                .as_deref(),
            Some("gui session permission rule matched")
        );
        resolver.resolve(&request("bash-third", "cargo:*"), &PermissionBehavior::Ask);
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn gui_allow_session_without_canonical_updates_does_not_create_broad_rule() {
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let callback_count_for_resolver = callback_count.clone();
        let resolver = test_permission_resolver(
            Some(Arc::new(move |_, _, _, _, _| {
                callback_count_for_resolver.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowSession.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "gui-session-no-rules".to_string(),
        );
        for tool_use_id in ["unknown-first", "unknown-second"] {
            let request = PermissionRequest::new(
                SessionId::new("gui-session-no-rules").unwrap(),
                ToolUseId::new(tool_use_id).unwrap(),
                "UnknownMutatingTool",
                "unknown tool needs approval",
            );
            assert_eq!(
                resolver
                    .resolve(&request, &PermissionBehavior::Ask)
                    .behavior,
                PermissionBehavior::Allow
            );
        }
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn gui_session_rules_survive_turn_resolvers_without_cross_session_leakage() {
        let rules = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let first = test_permission_resolver(
            Some(Arc::new(|_, _, _, _, _| {
                PermissionDecision::ApplySuggestions.into()
            })),
            rules.clone(),
            "session-a".to_string(),
        );
        let request = |tool_use_id: &str| {
            PermissionRequest::new(
                SessionId::new("protocol-session").unwrap(),
                ToolUseId::new(tool_use_id).unwrap(),
                "Bash",
                "shell command needs approval",
            )
            .with_permission_updates_json(
                serde_json::json!([{
                    "type": "addRules",
                    "rules": [{ "toolName": "Bash", "ruleContent": "cargo:*" }],
                    "behavior": "allow",
                    "destination": "session"
                }])
                .to_string(),
            )
        };
        first.resolve(&request("turn-one"), &PermissionBehavior::Ask);

        let same_session_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let same_session_count_for_callback = same_session_count.clone();
        let same_session = test_permission_resolver(
            Some(Arc::new(move |_, _, _, _, _| {
                same_session_count_for_callback.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::Deny.into()
            })),
            rules.clone(),
            "session-a".to_string(),
        );
        assert_eq!(
            same_session
                .resolve(&request("turn-two"), &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(
            same_session_count.load(std::sync::atomic::Ordering::SeqCst),
            0
        );

        let other_session_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let other_session_count_for_callback = other_session_count.clone();
        let other_session = test_permission_resolver(
            Some(Arc::new(move |_, _, _, _, _| {
                other_session_count_for_callback.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::Deny.into()
            })),
            rules,
            "session-b".to_string(),
        );
        assert_eq!(
            other_session
                .resolve(&request("other-session"), &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Deny
        );
        assert_eq!(
            other_session_count.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }

    #[test]
    fn persisted_permission_change_invalidates_existing_session_grant() {
        let rules = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let resolver = test_permission_resolver(
            Some(Arc::new(|_, _, _, _, _| {
                PermissionDecision::ApplySuggestions.into()
            })),
            rules,
            "epoch-session".to_string(),
        );
        let request = PermissionRequest::new(
            SessionId::new("epoch-session").unwrap(),
            ToolUseId::new("epoch-request").unwrap(),
            "Bash",
            "shell command needs approval",
        )
        .with_permission_updates_json(
            serde_json::json!([{
                "type": "addRules",
                "rules": [{ "toolName": "Bash", "ruleContent": "cargo:*" }],
                "behavior": "allow",
                "destination": "session"
            }])
            .to_string(),
        );
        resolver.resolve(&request, &PermissionBehavior::Ask);
        assert!(resolver.is_session_allowed(&request));

        // Simulate a persisted settings change without mutating the process
        // global used by other tests running in parallel.
        let current_epoch = crate::runtime::permission_config_epoch();
        resolver
            .session_epoch
            .store(current_epoch.saturating_add(1), Ordering::Release);
        assert!(!resolver.is_session_allowed(&request));
        assert_eq!(
            resolver
                .resolve(&request, &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );
        assert!(resolver.is_session_allowed(&request));
    }

    #[test]
    fn gui_permission_rules_recover_after_lock_poisoning() {
        let rules = Arc::new(Mutex::new(std::collections::HashMap::new()));
        let rules_to_poison = rules.clone();
        let _ = std::thread::spawn(move || {
            let _guard = rules_to_poison.lock().unwrap();
            panic!("poison GUI permission rule lock");
        })
        .join();
        let resolver = test_permission_resolver(
            Some(Arc::new(|_, _, _, _, _| {
                PermissionDecision::ApplySuggestions.into()
            })),
            rules,
            "poison-recovery".to_string(),
        );
        let request = PermissionRequest::new(
            SessionId::new("poison-recovery").unwrap(),
            ToolUseId::new("poisoned-tool").unwrap(),
            "Bash",
            "permission after poison",
        )
        .with_permission_updates_json(
            serde_json::json!([{
                "type": "addRules",
                "rules": [{ "toolName": "Bash", "ruleContent": "cargo:*" }],
                "behavior": "allow",
                "destination": "session"
            }])
            .to_string(),
        );

        assert_eq!(
            resolver
                .resolve(&request, &PermissionBehavior::Ask)
                .behavior,
            PermissionBehavior::Allow
        );
        assert!(resolver.is_session_allowed(&request));
    }

    #[test]
    fn gui_file_session_permission_is_directory_scoped() {
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let callback_count_for_resolver = callback_count.clone();
        let resolver = test_permission_resolver(
            Some(Arc::new(move |_, _, _, _, _| {
                callback_count_for_resolver.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowSession.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "file-session".to_string(),
        );
        let request = |tool_use_id: &str, file_path: &str| {
            PermissionRequest::new(
                SessionId::new("file-protocol-session").unwrap(),
                ToolUseId::new(tool_use_id).unwrap(),
                "Write",
                "write file",
            )
            .with_tool_input_json(serde_json::json!({ "file_path": file_path }).to_string())
        };
        resolver.resolve(
            &request("write-one", "D:\\workspace\\src\\one.rs"),
            &PermissionBehavior::Ask,
        );
        assert_eq!(
            resolver
                .resolve(
                    &request("write-two", "D:\\workspace\\src\\two.rs"),
                    &PermissionBehavior::Ask,
                )
                .message
                .as_deref(),
            Some("gui session permission rule matched")
        );
        resolver.resolve(
            &request("write-three", "D:\\workspace\\tests\\three.rs"),
            &PermissionBehavior::Ask,
        );
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn gui_poem_scope_covers_only_project_poem_root() {
        let callback_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let callback_count_for_resolver = callback_count.clone();
        let resolver = GuiCorePermissionResolver::new(
            Some(Arc::new(move |_, _, _, _, _| {
                callback_count_for_resolver.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                PermissionDecision::AllowPoemSession.into()
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "poem-scope-session".to_string(),
            PathBuf::from("D:/workspace"),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );
        let request = |tool_use_id: &str, file_path: &str| {
            PermissionRequest::new(
                SessionId::new("poem-scope-protocol").unwrap(),
                ToolUseId::new(tool_use_id).unwrap(),
                "Write",
                "write file",
            )
            .with_tool_input_json(serde_json::json!({ "file_path": file_path }).to_string())
        };
        resolver.resolve(
            &request("poem-one", "D:/workspace/.poem/agents/one.md"),
            &PermissionBehavior::Ask,
        );
        assert_eq!(
            resolver
                .resolve(
                    &request("poem-two", "D:/workspace/.poem/skills/two.md"),
                    &PermissionBehavior::Ask,
                )
                .message
                .as_deref(),
            Some("gui session permission rule matched")
        );
        resolver.resolve(
            &request("poem-outside", "D:/workspace/src/outside.rs"),
            &PermissionBehavior::Ask,
        );
        assert_eq!(callback_count.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn gui_permission_denial_feedback_reaches_core_response_message() {
        let resolver = test_permission_resolver(
            Some(Arc::new(|_, _, _, _, _| {
                crate::permission::PermissionResolution::new(PermissionDecision::Deny)
                    .with_message("Use the project temp directory instead")
            })),
            Arc::new(Mutex::new(std::collections::HashMap::new())),
            "feedback-session".to_string(),
        );
        let request = PermissionRequest::new(
            SessionId::new("feedback-protocol").unwrap(),
            ToolUseId::new("feedback-tool").unwrap(),
            "Write",
            "write file",
        );
        let response = resolver.resolve(&request, &PermissionBehavior::Ask);
        assert_eq!(response.behavior, PermissionBehavior::Deny);
        assert_eq!(
            response.message.as_deref(),
            Some("Use the project temp directory instead")
        );
    }

    #[test]
    fn explicit_overrides_are_applied_by_shared_cli_loader() {
        let working_directory =
            std::env::temp_dir().join(format!("poem-gui-runtime-source-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&working_directory).unwrap();
        let overrides = ConfigOverrides {
            api_key: Some("gui-key".to_string()),
            base_url: Some("https://gui.example/v1".to_string()),
            provider: Some("openai".to_string()),
            model: Some("gpt-test".to_string()),
            temperature: Some(0.4),
            top_p: Some(0.8),
            ..ConfigOverrides::default()
        };

        let context =
            load_cli_context_for_gui_workspace_with_overrides(&working_directory, overrides)
                .unwrap();

        assert_eq!(
            context.runtime_config.project.api.api_key.as_deref(),
            Some("gui-key")
        );
        assert_eq!(
            context.runtime_config.project.api.base_url.as_deref(),
            Some("https://gui.example/v1")
        );
        assert_eq!(
            context.runtime_config.project.api.provider.as_deref(),
            Some("openai")
        );
        assert_eq!(
            context.runtime_config.project.api.model.as_deref(),
            Some("gpt-test")
        );
        let _ = std::fs::remove_dir_all(working_directory);
    }
}
