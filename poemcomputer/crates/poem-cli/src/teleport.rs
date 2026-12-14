//! 传送模式命令。

use crate::{CliContext, CliError};
use poem_i18n::{t, t_with_params};
use poem_remote::{
    BridgeApiClient, BridgeApiConfig, CodeSessionApiClient, ReconnectConfig, RemotePermission,
    RemotePermissionMode, RemotePlatform, RemoteSessionRuntime, RemoteSessionRuntimeRunConfig,
    RemoteSessionRuntimeStopReason, SessionEvent, SessionState, TeleportHandoffAudit,
    TeleportHandoffSnapshot, TeleportSession, audit_teleport_handoff, normalize_remote_target,
};
use std::time::Duration;

/// Teleport CLI 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeleportAction {
    /// 查看状态。
    Status,
    /// 启动会话。
    Start,
    /// 停止会话。
    Stop,
    /// 模拟断线重连审计。
    Reconnect,
}

impl TeleportAction {
    /// 解析 CLI 动作。
    pub fn parse(action: Option<&str>) -> Result<Self, CliError> {
        match action.unwrap_or("status") {
            "status" => Ok(Self::Status),
            "start" => Ok(Self::Start),
            "stop" => Ok(Self::Stop),
            "reconnect" => Ok(Self::Reconnect),
            value => Err(CliError::Config {
                reason: t_with_params("teleport.unknownOperation", &[("value", value)]),
            }),
        }
    }

    /// 稳定动作名称。
    fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Reconnect => "reconnect",
        }
    }
}

/// Teleport 计划。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeleportPlan {
    /// 动作。
    pub action: TeleportAction,
    /// 工作区。
    pub workspace: String,
    /// 会话 ID。
    pub session_id: String,
    /// 远程目标。
    pub target: String,
    /// 远程平台。
    pub platform: RemotePlatform,
    /// 权限模式。
    pub permission_mode: RemotePermissionMode,
    /// 初始状态。
    pub initial_state: SessionState,
    /// 最终状态。
    pub final_state: SessionState,
    /// 是否连接。
    pub connected: bool,
    /// 重连最大次数。
    pub reconnect_max_attempts: u32,
    /// SSE 高水位线。
    pub last_sequence_num: u64,
    /// 事件摘要。
    pub events: Vec<String>,
    /// 可恢复的会话接管快照。
    pub handoff_snapshot: Option<TeleportHandoffSnapshot>,
    /// 接管审计结果。
    pub handoff_audit: Option<TeleportHandoffAudit>,
    /// 是否执行真实网络。
    pub executes_network: bool,
    /// 是否通过真实产品 runtime 启动/操作了远端 teleport 会话。
    pub executes_remote_launch: bool,
    /// 真实 runtime provider 未注入时的 fail-closed 阻塞说明。
    pub runtime_blocker: Option<String>,
}

/// 可注入的真实 teleport session runtime。
///
/// 默认 CLI 不持有该 runtime，因此 `teleport` 命令只输出本地可审计 plan。产品层显式
/// 注入后，命令才会走真实 SSE/session transport。
pub trait TeleportSessionRuntime {
    fn connect(&mut self) -> Result<(), poem_remote::RemoteError>;
    fn step_once(&mut self) -> Result<(Vec<SessionEvent>, usize), poem_remote::RemoteError>;
    fn run_until_idle(
        &mut self,
        config: RemoteSessionRuntimeRunConfig,
    ) -> Result<TeleportRuntimeRunSummary, poem_remote::RemoteError>;
    fn run_until_idle_with_cancellation(
        &mut self,
        config: RemoteSessionRuntimeRunConfig,
        cancellation: poem_remote::RemoteCancellationToken,
    ) -> Result<TeleportRuntimeRunSummary, poem_remote::RemoteError> {
        if cancellation.is_cancelled() {
            return Err(poem_remote::RemoteError::Cancelled);
        }
        self.run_until_idle(config)
    }
    fn flush_pending_responses(&mut self) -> Result<usize, poem_remote::RemoteError>;
    fn disconnect(&mut self);
    fn state(&self) -> SessionState;
    fn is_connected(&self) -> bool;
    fn last_sequence_num(&self) -> u64;
    fn take_events(&mut self) -> Vec<SessionEvent>;

    /// 返回 runtime 实际连接的远端 session ID。
    ///
    /// 自定义测试或宿主 runtime 可以不提供；由 CLI 配置创建的产品 runtime 必须提供，
    /// 以免 handoff 快照错误使用本地会话 ID。
    fn session_id(&self) -> Option<&str> {
        None
    }

    /// 终止远端 worker/session，而不只是关闭本地接收连接。
    fn stop_remote(&mut self) -> Result<(), poem_remote::RemoteError> {
        Err(poem_remote::RemoteError::InvalidInput {
            reason: t("cli.teleport.remoteTerminationUnsupported"),
        })
    }
}

impl TeleportSessionRuntime for RemoteSessionRuntime {
    fn connect(&mut self) -> Result<(), poem_remote::RemoteError> {
        RemoteSessionRuntime::connect(self)
    }

    fn step_once(&mut self) -> Result<(Vec<SessionEvent>, usize), poem_remote::RemoteError> {
        let step = RemoteSessionRuntime::step_once(self)?;
        Ok((step.events, step.flushed_responses))
    }

    fn run_until_idle(
        &mut self,
        config: RemoteSessionRuntimeRunConfig,
    ) -> Result<TeleportRuntimeRunSummary, poem_remote::RemoteError> {
        let result = RemoteSessionRuntime::run_until_idle(self, config)?;
        Ok(TeleportRuntimeRunSummary {
            events: result.events,
            flushed_responses: result.flushed_responses,
            steps: result.steps,
            reconnects: result.reconnects,
            stop_reason: result.stop_reason,
        })
    }

    fn run_until_idle_with_cancellation(
        &mut self,
        config: RemoteSessionRuntimeRunConfig,
        cancellation: poem_remote::RemoteCancellationToken,
    ) -> Result<TeleportRuntimeRunSummary, poem_remote::RemoteError> {
        let result =
            RemoteSessionRuntime::run_until_idle_with_cancellation(self, config, cancellation)?;
        Ok(TeleportRuntimeRunSummary {
            events: result.events,
            flushed_responses: result.flushed_responses,
            steps: result.steps,
            reconnects: result.reconnects,
            stop_reason: result.stop_reason,
        })
    }

    fn flush_pending_responses(&mut self) -> Result<usize, poem_remote::RemoteError> {
        RemoteSessionRuntime::flush_pending_responses(self)
    }

    fn disconnect(&mut self) {
        self.manager.disconnect();
    }

    fn state(&self) -> SessionState {
        self.manager.state()
    }

    fn is_connected(&self) -> bool {
        self.manager.is_connected()
    }

    fn last_sequence_num(&self) -> u64 {
        RemoteSessionRuntime::last_sequence_num(self)
    }

    fn take_events(&mut self) -> Vec<SessionEvent> {
        self.manager.take_events()
    }

    fn session_id(&self) -> Option<&str> {
        Some(self.manager.config.session_id.as_str())
    }
}

/// 由 CLI 配置创建的完整 teleport runtime。
///
/// session runtime 负责真实 SSE 收发，Bridge API client 负责真正终止远端会话；二者
/// 绑定同一个 session ID，避免 `/teleport stop` 只关闭本地连接却遗留远端会话。
pub struct ConfiguredTeleportSessionRuntime {
    session: Option<RemoteSessionRuntime>,
    archive_client: BridgeApiClient,
    session_id: String,
    stop_retry_attempts: u32,
    stop_retry_delay: Duration,
}

impl ConfiguredTeleportSessionRuntime {
    fn new(
        session: RemoteSessionRuntime,
        archive_client: BridgeApiClient,
        session_id: String,
    ) -> Self {
        Self {
            session: Some(session),
            archive_client,
            session_id,
            stop_retry_attempts: 3,
            stop_retry_delay: Duration::from_millis(250),
        }
    }

    fn archive_only(archive_client: BridgeApiClient, session_id: String) -> Self {
        Self {
            session: None,
            archive_client,
            session_id,
            stop_retry_attempts: 3,
            stop_retry_delay: Duration::from_millis(250),
        }
    }

    fn session_mut(&mut self) -> Result<&mut RemoteSessionRuntime, poem_remote::RemoteError> {
        self.session
            .as_mut()
            .ok_or_else(|| poem_remote::RemoteError::InvalidInput {
                reason: t("cli.teleport.stopOnlyRuntime"),
            })
    }
}

impl TeleportSessionRuntime for ConfiguredTeleportSessionRuntime {
    fn connect(&mut self) -> Result<(), poem_remote::RemoteError> {
        self.session_mut()?.connect()
    }

    fn step_once(&mut self) -> Result<(Vec<SessionEvent>, usize), poem_remote::RemoteError> {
        let step = self.session_mut()?.step_once()?;
        Ok((step.events, step.flushed_responses))
    }

    fn run_until_idle(
        &mut self,
        config: RemoteSessionRuntimeRunConfig,
    ) -> Result<TeleportRuntimeRunSummary, poem_remote::RemoteError> {
        let result = self.session_mut()?.run_until_idle(config)?;
        Ok(TeleportRuntimeRunSummary {
            events: result.events,
            flushed_responses: result.flushed_responses,
            steps: result.steps,
            reconnects: result.reconnects,
            stop_reason: result.stop_reason,
        })
    }

    fn run_until_idle_with_cancellation(
        &mut self,
        config: RemoteSessionRuntimeRunConfig,
        cancellation: poem_remote::RemoteCancellationToken,
    ) -> Result<TeleportRuntimeRunSummary, poem_remote::RemoteError> {
        let result = self
            .session_mut()?
            .run_until_idle_with_cancellation(config, cancellation)?;
        Ok(TeleportRuntimeRunSummary {
            events: result.events,
            flushed_responses: result.flushed_responses,
            steps: result.steps,
            reconnects: result.reconnects,
            stop_reason: result.stop_reason,
        })
    }

    fn flush_pending_responses(&mut self) -> Result<usize, poem_remote::RemoteError> {
        self.session_mut()?.flush_pending_responses()
    }

    fn disconnect(&mut self) {
        if let Some(session) = &mut self.session {
            session.manager.disconnect();
        }
    }

    fn state(&self) -> SessionState {
        self.session
            .as_ref()
            .map(|session| session.manager.state())
            .unwrap_or(SessionState::Disconnected)
    }

    fn is_connected(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|session| session.manager.is_connected())
    }

    fn last_sequence_num(&self) -> u64 {
        self.session
            .as_ref()
            .map(RemoteSessionRuntime::last_sequence_num)
            .unwrap_or(0)
    }

    fn take_events(&mut self) -> Vec<SessionEvent> {
        self.session
            .as_mut()
            .map(|session| session.manager.take_events())
            .unwrap_or_default()
    }

    fn session_id(&self) -> Option<&str> {
        Some(&self.session_id)
    }

    fn stop_remote(&mut self) -> Result<(), poem_remote::RemoteError> {
        let attempts = self.stop_retry_attempts.max(1);
        for attempt in 1..=attempts {
            match self.archive_client.archive_session(&self.session_id) {
                poem_remote::bridge_api::BridgeApiResult::Ok(()) => {
                    self.disconnect();
                    return Ok(());
                }
                poem_remote::bridge_api::BridgeApiResult::Fatal(error) => return Err(error),
                poem_remote::bridge_api::BridgeApiResult::Retryable(error) => {
                    if attempt == attempts {
                        return Err(error);
                    }
                    let multiplier = 1u32 << (attempt - 1).min(8);
                    std::thread::sleep(self.stop_retry_delay.saturating_mul(multiplier));
                }
            }
        }
        Err(poem_remote::RemoteError::ConnectionFailed {
            reason: "teleport_stop_issue=retry_loop_exhausted_without_result".to_string(),
        })
    }
}

/// 真实 teleport runtime 循环汇总。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeleportRuntimeRunSummary {
    pub events: Vec<SessionEvent>,
    pub flushed_responses: usize,
    pub steps: usize,
    pub reconnects: u32,
    pub stop_reason: RemoteSessionRuntimeStopReason,
}

impl TeleportPlan {
    /// 从 CLI 上下文构建计划。
    pub fn from_context(context: &CliContext, action: TeleportAction) -> Result<Self, CliError> {
        let target = context
            .config
            .get("teleport.target")
            .cloned()
            .unwrap_or_else(|| context.workspace_root.to_string_lossy().to_string());
        let session_id = context
            .config
            .get("teleport.sessionId")
            .or_else(|| context.config.get("bridge.sessionId"))
            .or_else(|| context.config.get("currentSessionId"))
            .cloned()
            .or_else(|| context.sessions.first().cloned())
            .unwrap_or_else(|| "session-local".to_string());
        Self::build(
            action,
            context.workspace_root.to_string_lossy().to_string(),
            session_id,
            target,
            RemotePlatform::Linux,
            permission_from_context(context),
        )
        .map_err(|error| CliError::Config {
            reason: error.to_string(),
        })
    }

    /// 构建可测试计划。
    pub fn build(
        action: TeleportAction,
        workspace: String,
        session_id: String,
        target: String,
        platform: RemotePlatform,
        permission: RemotePermission,
    ) -> Result<Self, poem_remote::RemoteError> {
        if workspace.trim().is_empty() {
            return Err(poem_remote::RemoteError::InvalidInput {
                reason: t("cli.teleport.workspaceEmpty"),
            });
        }
        if session_id.trim().is_empty() {
            return Err(poem_remote::RemoteError::InvalidInput {
                reason: t("cli.teleport.sessionIdEmpty"),
            });
        }
        if target.trim().is_empty() {
            return Err(poem_remote::RemoteError::InvalidInput {
                reason: t("cli.teleport.targetEmpty"),
            });
        }
        let reconnect_config = ReconnectConfig {
            max_attempts: 3,
            ..Default::default()
        };
        Ok(Self {
            action,
            workspace,
            session_id,
            target: normalize_remote_target(&target, platform),
            platform,
            permission_mode: permission.mode,
            initial_state: SessionState::Disconnected,
            final_state: SessionState::Disconnected,
            connected: false,
            reconnect_max_attempts: reconnect_config.max_attempts,
            last_sequence_num: 0,
            events: Vec::new(),
            handoff_snapshot: None,
            handoff_audit: None,
            executes_network: false,
            executes_remote_launch: false,
            runtime_blocker: runtime_blocker_for_action(action),
        })
    }

    /// 渲染稳定输出。
    pub fn render(&self) -> String {
        let mut lines = Vec::new();
        lines.push("teleport: plan".to_string());
        lines.push(format!("action={}", self.action.as_str()));
        lines.push(format!("workspace={}", self.workspace));
        lines.push(format!("session_id={}", self.session_id));
        lines.push(format!("target={}", self.target));
        lines.push(format!("platform={}", render_platform(self.platform)));
        lines.push(format!(
            "permission_mode={}",
            render_permission_mode(self.permission_mode)
        ));
        lines.push(format!(
            "initial_state={}",
            render_state(self.initial_state)
        ));
        lines.push(format!("final_state={}", render_state(self.final_state)));
        lines.push(format!("connected={}", self.connected));
        lines.push(format!(
            "reconnect_max_attempts={}",
            self.reconnect_max_attempts
        ));
        lines.push(format!("last_sequence_num={}", self.last_sequence_num));
        if let Some(snapshot) = &self.handoff_snapshot {
            lines.push(format!("handoff_session_id={}", snapshot.session_id));
            lines.push(format!("handoff_target={}", snapshot.target));
            lines.push(format!(
                "handoff_platform={}",
                render_platform(snapshot.platform)
            ));
            lines.push(format!(
                "handoff_permission_mode={}",
                render_permission_mode(snapshot.permission_mode)
            ));
            lines.push(format!("handoff_connected={}", snapshot.connected));
            lines.push(format!(
                "handoff_last_sequence_num={}",
                snapshot.last_sequence_num
            ));
            if let Some(audit) = &self.handoff_audit {
                lines.push(format!("handoff_can_take_over={}", audit.can_take_over()));
                lines.push(format!(
                    "handoff_resume_after_sequence_num={}",
                    audit.resume_after_sequence_num
                ));
                lines.push(format!("handoff_issues={}", audit.issues.len()));
            }
        } else {
            lines.push("handoff=<none>".to_string());
        }
        lines.push(format!("executes_network={}", self.executes_network));
        lines.push(format!(
            "executes_remote_launch={}",
            self.executes_remote_launch
        ));
        if let Some(blocker) = &self.runtime_blocker {
            lines.push(format!("blocked={blocker}"));
        }
        if self.events.is_empty() {
            lines.push("events=<none>".to_string());
        } else {
            for (index, event) in self.events.iter().enumerate() {
                lines.push(format!("event[{index}]={event}"));
            }
        }
        lines.join("\n")
    }
}

/// 使用真实 session runtime 构建 teleport 执行结果。
pub fn execute_teleport_with_runtime(
    context: &CliContext,
    action: TeleportAction,
    runtime: &mut dyn TeleportSessionRuntime,
) -> Result<TeleportPlan, CliError> {
    if action != TeleportAction::Status {
        permission_from_context(context)
            .require_allowed()
            .map_err(remote_error_to_cli)?;
    }
    let mut plan = TeleportPlan::from_context(context, action)?;
    if let Some(session_id) = runtime.session_id() {
        plan.session_id = session_id.to_string();
    }
    plan.events.clear();
    plan.handoff_snapshot = None;
    plan.handoff_audit = None;
    match action {
        TeleportAction::Status => {}
        TeleportAction::Start => {
            runtime.connect().map_err(remote_error_to_cli)?;
        }
        TeleportAction::Stop => {
            runtime.stop_remote().map_err(remote_error_to_cli)?;
        }
        TeleportAction::Reconnect => {
            if !runtime.is_connected() {
                runtime.connect().map_err(remote_error_to_cli)?;
            }
            let summary = runtime
                .run_until_idle_with_cancellation(
                    teleport_runtime_loop_config(context),
                    context.remote_cancellation.clone(),
                )
                .map_err(remote_error_to_cli)?;
            plan.events
                .extend(summary.events.into_iter().map(render_event));
            if summary.flushed_responses > 0 {
                plan.events.push(format!(
                    "control_responses_flushed:{}",
                    summary.flushed_responses
                ));
            }
            plan.events.push(format!("runtime_steps:{}", summary.steps));
            plan.events
                .push(format!("runtime_reconnects:{}", summary.reconnects));
            plan.events.push(format!(
                "runtime_stop_reason:{}",
                render_runtime_stop_reason(summary.stop_reason)
            ));
        }
    }

    plan.final_state = runtime.state();
    plan.connected = runtime.is_connected();
    plan.last_sequence_num = runtime.last_sequence_num();
    plan.events
        .extend(runtime.take_events().into_iter().map(render_event));
    if matches!(action, TeleportAction::Start | TeleportAction::Reconnect) && plan.connected {
        let session = TeleportSession::connect_for_platform(
            plan.target.clone(),
            plan.platform,
            RemotePermission {
                mode: plan.permission_mode,
            },
        )
        .map_err(remote_error_to_cli)?;
        let snapshot = session
            .handoff_snapshot(plan.session_id.clone(), plan.last_sequence_num)
            .map_err(remote_error_to_cli)?;
        plan.handoff_audit = Some(audit_teleport_handoff(
            &snapshot,
            &plan.session_id,
            plan.last_sequence_num,
        ));
        plan.handoff_snapshot = Some(snapshot);
    }
    plan.executes_network = !matches!(action, TeleportAction::Status);
    plan.executes_remote_launch =
        matches!(action, TeleportAction::Start | TeleportAction::Reconnect);
    plan.runtime_blocker = None;
    Ok(plan)
}

fn teleport_runtime_loop_config(context: &CliContext) -> RemoteSessionRuntimeRunConfig {
    RemoteSessionRuntimeRunConfig {
        max_steps: context
            .config
            .get("teleport.runtimeMaxSteps")
            .or_else(|| context.config.get("remote.runtimeMaxSteps"))
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(100),
        max_idle_steps: context
            .config
            .get("teleport.runtimeMaxIdleSteps")
            .or_else(|| context.config.get("remote.runtimeMaxIdleSteps"))
            .and_then(|value| value.parse::<usize>().ok())
            .filter(|value| *value > 0)
            .unwrap_or(3),
        retry_delay: context
            .config
            .get("teleport.runtimeRetryDelayMs")
            .or_else(|| context.config.get("remote.runtimeRetryDelayMs"))
            .and_then(|value| value.parse::<u64>().ok())
            .map(Duration::from_millis)
            .unwrap_or_else(|| Duration::from_millis(250)),
        max_reconnect_attempts: context
            .config
            .get("teleport.runtimeMaxReconnectAttempts")
            .or_else(|| context.config.get("remote.runtimeMaxReconnectAttempts"))
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(5),
        max_duration: context
            .config
            .get("teleport.runtimeMaxDurationMs")
            .or_else(|| context.config.get("remote.runtimeMaxDurationMs"))
            .and_then(|value| value.parse::<u64>().ok())
            .map(Duration::from_millis)
            .or(Some(Duration::from_secs(30))),
    }
}

/// 是否允许 `teleport` 命令按配置创建真实网络 runtime。
pub fn teleport_execute_network(context: &CliContext) -> bool {
    context
        .config
        .get("teleport.executeNetwork")
        .or_else(|| context.config.get("remote.executeNetwork"))
        .is_some_and(|value| matches!(value.as_str(), "true" | "1" | "yes" | "on"))
}

/// 从显式 CLI 配置创建真实 teleport session runtime。
///
/// 该函数会发起真实 HTTP 请求：先创建/选择 code session，再换取 worker credentials。
/// 调用方必须先确认 `teleport_execute_network(context)` 为 true。
pub fn build_teleport_session_runtime_from_context(
    context: &CliContext,
    action: TeleportAction,
) -> Result<ConfiguredTeleportSessionRuntime, CliError> {
    permission_from_context(context)
        .require_allowed()
        .map_err(remote_error_to_cli)?;
    let base_url = required_teleport_config_any(
        context,
        &[
            "teleport.apiBaseUrl",
            "bridge.apiBaseUrl",
            "apiBaseUrl",
            "base_url",
        ],
        &t("teleport.needApiBaseUrl"),
    )?;
    let access_token = required_teleport_config_any(
        context,
        &[
            "teleport.accessToken",
            "bridge.accessToken",
            "auth.token",
            "apiKey",
        ],
        &t("teleport.needAccessToken"),
    )?;
    let trusted_device_token = context
        .config
        .get("teleport.trustedDeviceToken")
        .or_else(|| context.config.get("bridge.trustedDeviceToken"))
        .map(String::as_str);
    let timeout = context
        .config
        .get("teleport.timeoutMs")
        .or_else(|| context.config.get("bridge.timeoutMs"))
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_secs(10));
    let client = CodeSessionApiClient::new(&base_url, timeout)
        .map_err(remote_error_to_cli)?
        .with_network_guard(crate::runtime::model_api_network_guard(context));
    let configured_session_id = context
        .config
        .get("teleport.sessionId")
        .or_else(|| context.config.get("bridge.sessionId"))
        .map(String::as_str)
        .filter(|value| value.starts_with("cse_"));
    let session_id = match (action, configured_session_id) {
        (_, Some(session_id)) => session_id.to_string(),
        (TeleportAction::Start, None) => {
            let title = context
                .config
                .get("teleport.title")
                .cloned()
                .unwrap_or_else(|| "Poem teleport session".to_string());
            let tags = context
                .config
                .get("teleport.tags")
                .map(|value| {
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|tag| !tag.is_empty())
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_else(|| vec!["teleport".to_string()]);
            client
                .create_code_session(&access_token, &title, &tags)
                .map_err(remote_error_to_cli)?
        }
        (TeleportAction::Stop | TeleportAction::Reconnect, None) => {
            return Err(CliError::Config {
                reason: t("cli.teleport.stopReconnectRequiresSessionId"),
            });
        }
        (TeleportAction::Status, None) => {
            return Err(CliError::Config {
                reason: t("cli.teleport.statusRequiresSessionId"),
            });
        }
    };
    let network_guard = crate::runtime::model_api_network_guard(context);
    let archive_client = BridgeApiClient::new(BridgeApiConfig {
        base_url: base_url.clone(),
        access_token: access_token.clone(),
        runner_version: env!("CARGO_PKG_VERSION").to_string(),
        timeout,
        trusted_device_token: trusted_device_token.map(ToString::to_string),
    })
    .with_network_guard(network_guard.clone());
    if action == TeleportAction::Stop {
        return Ok(ConfiguredTeleportSessionRuntime::archive_only(
            archive_client,
            session_id,
        ));
    }
    let org_uuid = required_teleport_config_any(
        context,
        &["teleport.orgUuid", "orgUuid", "organizationUuid"],
        &t("teleport.needOrgUuid"),
    )?;
    let credentials = client
        .fetch_remote_credentials(&session_id, &access_token, trusted_device_token)
        .map_err(remote_error_to_cli)?;
    let session = RemoteSessionRuntime::from_credentials_with_network_guard(
        &session_id,
        org_uuid,
        credentials,
        network_guard.clone(),
    )
    .map_err(remote_error_to_cli)?;
    Ok(ConfiguredTeleportSessionRuntime::new(
        session,
        archive_client,
        session_id,
    ))
}

/// 渲染传送模式命令输出。
///
/// `context` 是 CLI 上下文；`action` 是可选操作。
/// 当前命令使用 `poem-remote` 的 TeleportSession 和 RemoteSessionManager 建立本地可审计状态机；
/// 不访问真实网络，不创建远程环境，不伪造远端已经完成接管。
pub fn render_teleport(context: &CliContext, action: Option<&str>) -> Result<String, CliError> {
    let action = TeleportAction::parse(action)?;
    render_teleport_plan_without_runtime(context, action)
}

/// 渲染未注入产品 runtime 时的 teleport 本地计划。
///
/// `status` 是只读审计，可以成功返回；`start`/`stop`/`reconnect` 会改变远端会话语义，
/// 如果只有本地 state-machine plan，则必须 fail-closed。
pub fn render_teleport_plan_without_runtime(
    context: &CliContext,
    action: TeleportAction,
) -> Result<String, CliError> {
    let mut plan = TeleportPlan::from_context(context, action)?;
    if action != TeleportAction::Status {
        plan.final_state = plan.initial_state;
        plan.connected = false;
        plan.last_sequence_num = 0;
        plan.events.clear();
        plan.handoff_snapshot = None;
        plan.handoff_audit = None;
    }
    let rendered = plan.render();
    if action == TeleportAction::Status {
        Ok(rendered)
    } else {
        Err(CliError::Config { reason: rendered })
    }
}

fn remote_error_to_cli(error: poem_remote::RemoteError) -> CliError {
    CliError::Config {
        reason: error.to_string(),
    }
}

fn required_teleport_config_any(
    context: &CliContext,
    keys: &[&str],
    missing_reason: &str,
) -> Result<String, CliError> {
    keys.iter()
        .find_map(|key| {
            context.config.get(*key).and_then(|value| {
                let trimmed = value.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            })
        })
        .ok_or_else(|| CliError::Config {
            reason: missing_reason.to_string(),
        })
}

/// 根据 CLI 权限模式生成远程权限。
fn permission_from_context(context: &CliContext) -> RemotePermission {
    let mode = match context
        .config
        .get("permissionMode")
        .map(String::as_str)
        .unwrap_or("ask")
    {
        "allow" | "acceptEdits" | "bypassPermissions" => RemotePermissionMode::Allow,
        "deny" | "readonly" => RemotePermissionMode::Deny,
        _ => RemotePermissionMode::Ask,
    };
    RemotePermission { mode }
}

/// 渲染远程事件。
fn render_event(event: SessionEvent) -> String {
    match event {
        SessionEvent::Connected => "connected".to_string(),
        SessionEvent::Disconnected => "disconnected".to_string(),
        SessionEvent::Reconnecting => "reconnecting".to_string(),
        SessionEvent::Failed(reason) => format!("failed:{reason}"),
        SessionEvent::PermissionRequest(detail) => {
            format!("permission_request:{}", detail.request_id)
        }
        SessionEvent::PermissionCancelled { request_id, .. } => {
            format!("permission_cancelled:{request_id}")
        }
        SessionEvent::UserMessage(_) => "user_message".to_string(),
        SessionEvent::AssistantMessage(_) => "assistant_message".to_string(),
        SessionEvent::SystemMessage(_) => "system_message".to_string(),
        SessionEvent::StreamEvent(_) => "stream_event".to_string(),
    }
}

/// 渲染会话状态。
fn render_state(state: SessionState) -> &'static str {
    match state {
        SessionState::Disconnected => "disconnected",
        SessionState::Connecting => "connecting",
        SessionState::Connected => "connected",
        SessionState::Reconnecting => "reconnecting",
        SessionState::Failed => "failed",
    }
}

fn render_runtime_stop_reason(reason: RemoteSessionRuntimeStopReason) -> &'static str {
    match reason {
        RemoteSessionRuntimeStopReason::Idle => "idle",
        RemoteSessionRuntimeStopReason::MaxSteps => "max_steps",
        RemoteSessionRuntimeStopReason::TimeLimit => "time_limit",
    }
}

fn runtime_blocker_for_action(action: TeleportAction) -> Option<String> {
    match action {
        TeleportAction::Status => None,
        TeleportAction::Start => Some(
            "teleport start requires an injected product runtime provider; local output is a handoff/state-machine plan only"
                .to_string(),
        ),
        TeleportAction::Stop => Some(
            "teleport stop requires an injected product runtime provider; local output does not terminate a remote session"
                .to_string(),
        ),
        TeleportAction::Reconnect => Some(
            "teleport reconnect requires an injected product runtime provider; local output is a reconnect/handoff audit only"
                .to_string(),
        ),
    }
}

/// 渲染平台。
fn render_platform(platform: RemotePlatform) -> &'static str {
    match platform {
        RemotePlatform::Windows => "windows",
        RemotePlatform::Macos => "macos",
        RemotePlatform::Linux => "linux",
        RemotePlatform::Ssh => "ssh",
    }
}

/// 渲染权限模式。
fn render_permission_mode(mode: RemotePermissionMode) -> &'static str {
    match mode {
        RemotePermissionMode::Allow => "allow",
        RemotePermissionMode::Deny => "deny",
        RemotePermissionMode::Ask => "ask",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teleport_default_status() {
        let context = CliContext::snapshot();
        let result = render_teleport(&context, None).unwrap();
        assert!(result.contains("teleport: plan"));
        assert!(result.contains("action=status"));
        assert!(result.contains("executes_network=false"));
        assert!(result.contains("executes_remote_launch=false"));
        assert!(!result.contains("blocked=teleport"));
    }

    #[test]
    fn teleport_start_fails_closed_without_product_runtime_provider() {
        let context = CliContext::snapshot();
        let error = render_teleport(&context, Some("start")).unwrap_err();
        let result = error.to_string();
        assert!(result.contains("action=start"));
        assert!(result.contains("final_state=disconnected"));
        assert!(result.contains("connected=false"));
        assert!(result.contains("last_sequence_num=0"));
        assert!(result.contains("handoff=<none>"));
        assert!(result.contains("executes_remote_launch=false"));
        assert!(
            result.contains("blocked=teleport start requires an injected product runtime provider")
        );
        assert!(result.contains("events=<none>"));
    }

    #[test]
    fn teleport_reconnect_fails_closed_without_product_runtime_provider() {
        let context = CliContext::snapshot();
        let error = render_teleport(&context, Some("reconnect")).unwrap_err();
        let result = error.to_string();
        assert!(result.contains("action=reconnect"));
        assert!(result.contains("final_state=disconnected"));
        assert!(result.contains("connected=false"));
        assert!(result.contains("last_sequence_num=0"));
        assert!(result.contains("handoff=<none>"));
        assert!(result.contains("executes_remote_launch=false"));
        assert!(
            result.contains(
                "blocked=teleport reconnect requires an injected product runtime provider"
            )
        );
        assert!(result.contains("events=<none>"));
    }

    #[test]
    fn teleport_stop_fails_closed_without_product_runtime_provider() {
        let context = CliContext::snapshot();
        let error = render_teleport(&context, Some("stop")).unwrap_err();
        let result = error.to_string();
        assert!(result.contains("action=stop"));
        assert!(result.contains("final_state=disconnected"));
        assert!(result.contains("connected=false"));
        assert!(result.contains("handoff=<none>"));
        assert!(result.contains("executes_remote_launch=false"));
        assert!(
            result.contains("blocked=teleport stop requires an injected product runtime provider")
        );
        assert!(result.contains("events=<none>"));
    }

    #[test]
    fn teleport_rejects_unknown() {
        let context = CliContext::snapshot();
        assert!(render_teleport(&context, Some("unknown")).is_err());
    }

    #[test]
    fn teleport_network_runtime_does_not_use_snapshot_session_fallback() {
        let source = include_str!("teleport.rs");
        let forbidden = ["or_else(|| context.sessions", ".first())"].concat();
        assert!(!source.contains(&forbidden));
    }

    #[test]
    fn teleport_plan_preserves_denied_permission_without_executing() {
        let plan = TeleportPlan::build(
            TeleportAction::Start,
            ".".to_string(),
            "session".to_string(),
            "target".to_string(),
            RemotePlatform::Linux,
            RemotePermission {
                mode: RemotePermissionMode::Deny,
            },
        )
        .unwrap();
        assert_eq!(plan.permission_mode, RemotePermissionMode::Deny);
        assert!(!plan.executes_network);
        assert!(!plan.connected);
    }

    #[test]
    fn teleport_execution_requires_explicit_allow_before_runtime_call() {
        struct PanicRuntime;

        impl TeleportSessionRuntime for PanicRuntime {
            fn connect(&mut self) -> Result<(), poem_remote::RemoteError> {
                panic!("runtime must not be reached while permission is ask")
            }
            fn step_once(
                &mut self,
            ) -> Result<(Vec<SessionEvent>, usize), poem_remote::RemoteError> {
                panic!("runtime must not be reached")
            }
            fn run_until_idle(
                &mut self,
                _config: RemoteSessionRuntimeRunConfig,
            ) -> Result<TeleportRuntimeRunSummary, poem_remote::RemoteError> {
                panic!("runtime must not be reached")
            }
            fn flush_pending_responses(&mut self) -> Result<usize, poem_remote::RemoteError> {
                panic!("runtime must not be reached")
            }
            fn disconnect(&mut self) {}
            fn state(&self) -> SessionState {
                SessionState::Disconnected
            }
            fn is_connected(&self) -> bool {
                false
            }
            fn last_sequence_num(&self) -> u64 {
                0
            }
            fn take_events(&mut self) -> Vec<SessionEvent> {
                Vec::new()
            }
        }

        let context = CliContext::snapshot();
        let error =
            execute_teleport_with_runtime(&context, TeleportAction::Start, &mut PanicRuntime)
                .unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
    }
}
