//! 远程 Bridge 与 remote-setup CLI 审计入口。

use crate::{CliContext, CliError};
use poem_i18n::t_with_params;
use poem_remote::{
    BridgeApiClient, BridgeApiConfig, BridgeEnvironmentConfig, RemoteBridge, RemotePermission,
    RemotePermissionMode, RemotePreconditions, bridge_api::BridgeApiResult,
    check_remote_preconditions,
};
use std::time::Duration;

/// Bridge CLI 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeCliAction {
    /// 查看状态。
    Status,
    /// 本地附加会话。
    Attach,
    /// 轮询远端工作。
    Poll,
    /// 确认远端工作。
    Ack,
    /// 发送心跳审计。
    Heartbeat,
    /// 归档远端会话。
    Archive,
    /// 重连审计。
    Reconnect,
}

impl BridgeCliAction {
    fn parse(action: Option<&str>) -> Result<Self, CliError> {
        match action.unwrap_or("status") {
            "status" => Ok(Self::Status),
            "attach" | "start" => Ok(Self::Attach),
            "poll" => Ok(Self::Poll),
            "ack" | "acknowledge" => Ok(Self::Ack),
            "heartbeat" => Ok(Self::Heartbeat),
            "archive" => Ok(Self::Archive),
            "reconnect" => Ok(Self::Reconnect),
            value => Err(CliError::Config {
                reason: t_with_params("cli.unknownBridgeAction", &[("value", value)]),
            }),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Attach => "attach",
            Self::Poll => "poll",
            Self::Ack => "ack",
            Self::Heartbeat => "heartbeat",
            Self::Archive => "archive",
            Self::Reconnect => "reconnect",
        }
    }
}

/// remote-setup CLI 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteSetupAction {
    /// 查看配置状态。
    Status,
    /// 生成注册计划。
    Plan,
    /// 校验前置条件。
    Check,
}

impl RemoteSetupAction {
    fn parse(action: Option<&str>) -> Result<Self, CliError> {
        match action.unwrap_or("status") {
            "status" => Ok(Self::Status),
            "plan" | "setup" => Ok(Self::Plan),
            "check" => Ok(Self::Check),
            value => Err(CliError::Config {
                reason: t_with_params("cli.unknownRemoteSetupAction", &[("value", value)]),
            }),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Plan => "plan",
            Self::Check => "check",
        }
    }
}

/// 渲染 Bridge 命令。
pub fn render_bridge(context: &CliContext, action: Option<&str>) -> Result<String, CliError> {
    let action = BridgeCliAction::parse(action)?;
    let session_id = bridge_session_id_for_display(context);
    let mut bridge = RemoteBridge::new();
    let mut lines = Vec::new();

    match action {
        BridgeCliAction::Status => {}
        BridgeCliAction::Attach
        | BridgeCliAction::Poll
        | BridgeCliAction::Ack
        | BridgeCliAction::Heartbeat
        | BridgeCliAction::Archive => {
            bridge.attach(session_id.clone());
        }
        BridgeCliAction::Reconnect => {
            bridge.attach(session_id.clone());
            bridge.set_state(poem_remote::BridgeState::Reconnecting);
        }
    }

    let permission = permission_from_context(context);
    lines.push("bridge: plan".to_string());
    lines.push(format!("action={}", action.as_str()));
    lines.push(format!("session_id={session_id}"));
    lines.push(format!("state={}", render_bridge_state(bridge.state())));
    lines.push(format!(
        "permission_mode={}",
        render_permission(permission.mode)
    ));
    lines.push(format!("pending_messages={}", bridge.pending_count()));
    lines.push("api_client=poem-remote::BridgeApiClient".to_string());
    lines.push("transport_model=poem-remote::RemoteBridge".to_string());
    if bridge_execute_network(context) && action != BridgeCliAction::Status {
        permission
            .require_allowed()
            .map_err(|error| CliError::Config {
                reason: error.to_string(),
            })?;
        let execution = execute_bridge_api_action(context, action, &session_id)?;
        lines.push("executes_network=true".to_string());
        lines.extend(execution);
    } else {
        lines.push("executes_network=false".to_string());
        if action != BridgeCliAction::Status {
            lines.push(format!("blocked={}", poem_i18n::t("cli.bridge.blocked")));
            lines.push(format!("reason={}", poem_i18n::t("cli.bridge.reason")));
            return Err(CliError::Config {
                reason: lines.join("\n"),
            });
        }
    }
    Ok(lines.join("\n"))
}

/// 渲染 remote-setup 命令。
pub fn render_remote_setup(context: &CliContext, action: Option<&str>) -> Result<String, CliError> {
    let action = RemoteSetupAction::parse(action)?;
    let explicit_session_id = explicit_bridge_session_id(context);
    let session_id = explicit_session_id
        .as_deref()
        .unwrap_or("<none>")
        .to_string();
    let api_base_url = context
        .config
        .get("apiBaseUrl")
        .or_else(|| context.config.get("base_url"))
        .cloned()
        .unwrap_or_else(|| "https://api.poem.ai".to_string());
    let org_uuid = context
        .config
        .get("orgUuid")
        .cloned()
        .unwrap_or_else(|| "local".to_string());
    let authenticated = context.config.contains_key("apiKey")
        || context.config.contains_key("auth.token")
        || context.config.contains_key("oauthToken")
        || context.config.contains_key("bridge.accessToken");
    let preconditions = RemotePreconditions {
        has_session_id: explicit_session_id.is_some(),
        has_api_base_url: !api_base_url.trim().is_empty(),
        has_org_uuid: !org_uuid.trim().is_empty(),
        authenticated,
        supported_platform: true,
        network_allowed: bridge_execute_network(context),
    };
    let report = check_remote_preconditions(&preconditions);
    let env = BridgeEnvironmentConfig {
        machine_name: "localhost".to_string(),
        directory: context.workspace_root.to_string_lossy().to_string(),
        branch: context
            .config
            .get("git.branch")
            .cloned()
            .unwrap_or_else(|| "main".to_string()),
        bridge_id: format!("bridge-{session_id}"),
        ..Default::default()
    };

    let mut lines = Vec::new();
    lines.push("remote-setup: plan".to_string());
    lines.push(format!("action={}", action.as_str()));
    lines.push(format!("session_id={session_id}"));
    lines.push(format!("api_base_url={api_base_url}"));
    lines.push(format!("org_uuid={org_uuid}"));
    lines.push(format!("machine_name={}", env.machine_name));
    lines.push(format!("bridge_id={}", env.bridge_id));
    lines.push(format!("directory={}", env.directory));
    lines.push(format!("branch={}", env.branch));
    lines.push(format!("ready={}", report.ready));
    if report.missing.is_empty() {
        lines.push("missing=<none>".to_string());
    } else {
        lines.push(format!("missing={}", report.missing.join(",")));
    }
    lines.push("register_client=poem-remote::BridgeApiClient::register_environment".to_string());
    lines.push("executes_network=false".to_string());
    if matches!(action, RemoteSetupAction::Plan) {
        lines.push(format!(
            "blocked={}",
            poem_i18n::t("cli.bridge.remoteSetupBlocked")
        ));
        lines.push(format!(
            "reason={}",
            poem_i18n::t("cli.bridge.remoteSetupReason")
        ));
        Err(CliError::Config {
            reason: lines.join("\n"),
        })
    } else {
        Ok(lines.join("\n"))
    }
}

fn bridge_session_id_for_display(context: &CliContext) -> String {
    explicit_bridge_session_id(context).unwrap_or_else(|| "<none>".to_string())
}

fn explicit_bridge_session_id(context: &CliContext) -> Option<String> {
    context
        .config
        .get("bridge.sessionId")
        .or_else(|| context.config.get("currentSessionId"))
        .or_else(|| context.config.get("current_session_id"))
        .or_else(|| context.config.get("sessionId"))
        .filter(|value| !value.trim().is_empty())
        .cloned()
}

fn required_bridge_session_id(context: &CliContext) -> Result<String, CliError> {
    explicit_bridge_session_id(context).ok_or_else(|| CliError::Config {
        reason: t_with_params("bridge.executeNetworkNeedsSessionId", &[]),
    })
}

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

fn render_bridge_state(state: poem_remote::BridgeState) -> &'static str {
    match state {
        poem_remote::BridgeState::Idle => "idle",
        poem_remote::BridgeState::Attached => "attached",
        poem_remote::BridgeState::Reconnecting => "reconnecting",
        poem_remote::BridgeState::Failed => "failed",
    }
}

fn render_permission(mode: RemotePermissionMode) -> &'static str {
    match mode {
        RemotePermissionMode::Allow => "allow",
        RemotePermissionMode::Deny => "deny",
        RemotePermissionMode::Ask => "ask",
    }
}

/// 判断 Bridge CLI 是否允许执行真实网络请求。
///
/// `context` 是 CLI 上下文；返回值只读取显式配置，不从环境变量隐式启用网络。
fn bridge_execute_network(context: &CliContext) -> bool {
    context
        .config
        .get("bridge.executeNetwork")
        .or_else(|| context.config.get("remote.executeNetwork"))
        .is_some_and(|value| matches!(value.as_str(), "true" | "1" | "yes" | "on"))
}

/// 执行 Bridge API 动作。
///
/// `context` 是 CLI 上下文；`action` 是已经解析的动作；`session_id` 是当前会话 ID。
/// 返回值是可追加到 CLI 输出的审计行。函数会发起真实 HTTP 请求，调用方必须先完成显式
/// 网络开关判断。
fn execute_bridge_api_action(
    context: &CliContext,
    action: BridgeCliAction,
    session_id: &str,
) -> Result<Vec<String>, CliError> {
    let mut client = BridgeApiClient::new(bridge_api_config(context)?)
        .with_network_guard(crate::runtime::model_api_network_guard(context));
    match action {
        BridgeCliAction::Attach => {
            let session_id = if context.config.contains_key("bridge.id") {
                session_id.to_string()
            } else {
                required_bridge_session_id(context)?
            };
            execute_bridge_register(context, &mut client, &session_id)
        }
        BridgeCliAction::Poll => execute_bridge_poll(context, &mut client),
        BridgeCliAction::Ack => execute_bridge_ack(context, &mut client),
        BridgeCliAction::Heartbeat => execute_bridge_heartbeat(context, &mut client),
        BridgeCliAction::Archive => execute_bridge_archive(context, &mut client),
        BridgeCliAction::Reconnect => {
            let session_id = required_bridge_session_id(context)?;
            execute_bridge_reconnect(context, &mut client, &session_id)
        }
        BridgeCliAction::Status => Ok(vec!["api_action=none".to_string()]),
    }
}

/// 执行真实环境注册。
///
/// `context` 是 CLI 上下文；`client` 是真实 Bridge API 客户端；`session_id` 用于构造
/// 兼容旧版的 bridge id。成功时返回环境 ID，失败时保留错误分类。
fn execute_bridge_register(
    context: &CliContext,
    client: &mut BridgeApiClient,
    session_id: &str,
) -> Result<Vec<String>, CliError> {
    let result = client.register_environment(&bridge_environment_config(context, session_id));
    match result {
        BridgeApiResult::Ok(registration) => Ok(vec![
            "api_action=register_environment".to_string(),
            format!("environment_id={}", registration.environment_id),
            "api_result=ok".to_string(),
        ]),
        BridgeApiResult::Fatal(error) => Err(remote_error("register_environment", error, false)),
        BridgeApiResult::Retryable(error) => Err(remote_error("register_environment", error, true)),
    }
}

/// 执行真实工作轮询。
///
/// `context` 是 CLI 上下文；`client` 是真实 Bridge API 客户端。函数要求显式配置
/// `bridge.environmentId` 和 `bridge.environmentSecret`，用于恢复 register 后的 poll 凭据。
fn execute_bridge_poll(
    context: &CliContext,
    client: &mut BridgeApiClient,
) -> Result<Vec<String>, CliError> {
    let environment_id = required_bridge_config(context, "bridge.environmentId")?;
    let environment_secret = required_bridge_config(context, "bridge.environmentSecret")?;
    match client.restore_environment_credentials(environment_id.clone(), environment_secret) {
        BridgeApiResult::Ok(()) => {}
        BridgeApiResult::Fatal(error) => {
            return Err(remote_error(
                "restore_environment_credentials",
                error,
                false,
            ));
        }
        BridgeApiResult::Retryable(error) => {
            return Err(remote_error("restore_environment_credentials", error, true));
        }
    }
    let result = client.poll_for_work(&environment_id, None);
    match result {
        BridgeApiResult::Ok(Some(work)) => Ok(vec![
            "api_action=poll_for_work".to_string(),
            format!("environment_id={environment_id}"),
            format!("work_id={}", work.id),
            format!("work_type={}", work.work_type),
            format!("work_state={}", work.state),
            format!("work_session_id={}", work.session_id),
            "api_result=ok".to_string(),
        ]),
        BridgeApiResult::Ok(None) => Ok(vec![
            "api_action=poll_for_work".to_string(),
            format!("environment_id={environment_id}"),
            "work=<none>".to_string(),
            "api_result=ok".to_string(),
        ]),
        BridgeApiResult::Fatal(error) => Err(remote_error("poll_for_work", error, false)),
        BridgeApiResult::Retryable(error) => Err(remote_error("poll_for_work", error, true)),
    }
}

/// 执行真实工作确认。
///
/// `context` 是 CLI 上下文；`client` 是真实 Bridge API 客户端。环境 ID、工作 ID 和
/// session token 必须显式提供，避免确认错误远端工作。
fn execute_bridge_ack(
    context: &CliContext,
    client: &mut BridgeApiClient,
) -> Result<Vec<String>, CliError> {
    let environment_id = required_bridge_config(context, "bridge.environmentId")?;
    let work_id = required_bridge_config(context, "bridge.workId")?;
    let session_token = required_bridge_config(context, "bridge.sessionToken")?;
    let result = client.acknowledge_work(&environment_id, &work_id, &session_token);
    match result {
        BridgeApiResult::Ok(()) => Ok(vec![
            "api_action=acknowledge_work".to_string(),
            format!("environment_id={environment_id}"),
            format!("work_id={work_id}"),
            "api_result=ok".to_string(),
        ]),
        BridgeApiResult::Fatal(error) => Err(remote_error("acknowledge_work", error, false)),
        BridgeApiResult::Retryable(error) => Err(remote_error("acknowledge_work", error, true)),
    }
}

/// 执行真实会话归档。
///
/// `context` 是 CLI 上下文；`client` 是真实 Bridge API 客户端。会话 ID 优先读取
/// `bridge.sessionId`，未设置时失败；Rust 不从 session 快照猜测远端会话。
fn execute_bridge_archive(
    context: &CliContext,
    client: &mut BridgeApiClient,
) -> Result<Vec<String>, CliError> {
    let session_id = required_bridge_session_id(context)?;
    let result = client.archive_session(&session_id);
    match result {
        BridgeApiResult::Ok(()) => Ok(vec![
            "api_action=archive_session".to_string(),
            format!("archive_session_id={session_id}"),
            "api_result=ok".to_string(),
        ]),
        BridgeApiResult::Fatal(error) => Err(remote_error("archive_session", error, false)),
        BridgeApiResult::Retryable(error) => Err(remote_error("archive_session", error, true)),
    }
}

/// 执行真实工作心跳。
///
/// `context` 是 CLI 上下文；`client` 是真实 Bridge API 客户端。环境 ID、工作 ID 和
/// session token 必须由配置显式提供，避免 CLI 猜测远端状态。
fn execute_bridge_heartbeat(
    context: &CliContext,
    client: &mut BridgeApiClient,
) -> Result<Vec<String>, CliError> {
    let environment_id = required_bridge_config(context, "bridge.environmentId")?;
    let work_id = required_bridge_config(context, "bridge.workId")?;
    let session_token = required_bridge_config(context, "bridge.sessionToken")?;
    let result = client.heartbeat_work(&environment_id, &work_id, &session_token);
    match result {
        BridgeApiResult::Ok(heartbeat) => Ok(vec![
            "api_action=heartbeat_work".to_string(),
            format!("environment_id={environment_id}"),
            format!("work_id={work_id}"),
            format!("lease_extended={}", heartbeat.lease_extended),
            format!("heartbeat_state={}", heartbeat.state),
            "api_result=ok".to_string(),
        ]),
        BridgeApiResult::Fatal(error) => Err(remote_error("heartbeat_work", error, false)),
        BridgeApiResult::Retryable(error) => Err(remote_error("heartbeat_work", error, true)),
    }
}

/// 执行真实会话重连。
///
/// `context` 是 CLI 上下文；`client` 是真实 Bridge API 客户端；`session_id` 是当前会话。
/// 环境 ID 必须显式配置，防止误向错误远端发送重连请求。
fn execute_bridge_reconnect(
    context: &CliContext,
    client: &mut BridgeApiClient,
    session_id: &str,
) -> Result<Vec<String>, CliError> {
    let environment_id = required_bridge_config(context, "bridge.environmentId")?;
    let result = client.reconnect_session(&environment_id, session_id);
    match result {
        BridgeApiResult::Ok(()) => Ok(vec![
            "api_action=reconnect_session".to_string(),
            format!("environment_id={environment_id}"),
            "api_result=ok".to_string(),
        ]),
        BridgeApiResult::Fatal(error) => Err(remote_error("reconnect_session", error, false)),
        BridgeApiResult::Retryable(error) => Err(remote_error("reconnect_session", error, true)),
    }
}

/// 构造 Bridge API 配置。
///
/// `context` 是 CLI 上下文；返回值包含真实 HTTP base URL、访问令牌和超时。缺失
/// base URL 或 token 时返回配置错误，不会降级为假成功。
fn bridge_api_config(context: &CliContext) -> Result<BridgeApiConfig, CliError> {
    let base_url = context
        .config
        .get("bridge.apiBaseUrl")
        .or_else(|| context.config.get("apiBaseUrl"))
        .or_else(|| context.config.get("base_url"))
        .cloned()
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("bridge.executeNetworkNeedsApiBaseUrl", &[]),
        })?;
    let access_token = context
        .config
        .get("bridge.accessToken")
        .or_else(|| context.config.get("auth.token"))
        .or_else(|| context.config.get("apiKey"))
        .cloned()
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("bridge.executeNetworkNeedsAccessToken", &[]),
        })?;
    let runner_version = context
        .config
        .get("bridge.runnerVersion")
        .cloned()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let timeout = context
        .config
        .get("bridge.timeoutMs")
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or_else(|| Duration::from_secs(10));
    let trusted_device_token = context.config.get("bridge.trustedDeviceToken").cloned();
    Ok(BridgeApiConfig {
        base_url,
        access_token,
        runner_version,
        timeout,
        trusted_device_token,
    })
}

/// 构造 Bridge 环境注册配置。
///
/// `context` 是 CLI 上下文；`session_id` 用于默认 bridge id。返回值复用旧环境注册
/// 字段，不读取 Git 或主机外部状态。
fn bridge_environment_config(context: &CliContext, session_id: &str) -> BridgeEnvironmentConfig {
    BridgeEnvironmentConfig {
        machine_name: context
            .config
            .get("bridge.machineName")
            .cloned()
            .unwrap_or_else(|| "localhost".to_string()),
        directory: context.workspace_root.to_string_lossy().to_string(),
        branch: context
            .config
            .get("git.branch")
            .cloned()
            .unwrap_or_else(|| "main".to_string()),
        git_repo_url: context.config.get("git.remoteUrl").cloned(),
        max_sessions: context
            .config
            .get("bridge.maxSessions")
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(32),
        worker_type: context
            .config
            .get("bridge.workerType")
            .cloned()
            .unwrap_or_else(|| "poem_code".to_string()),
        bridge_id: context
            .config
            .get("bridge.id")
            .cloned()
            .unwrap_or_else(|| format!("bridge-{session_id}")),
        reuse_environment_id: context.config.get("bridge.reuseEnvironmentId").cloned(),
    }
}

/// 读取必需 Bridge 配置字段。
///
/// `context` 是 CLI 上下文；`key` 是配置键名。缺失或空白时返回配置错误。
fn required_bridge_config(context: &CliContext, key: &str) -> Result<String, CliError> {
    context
        .config
        .get(key)
        .filter(|value| !value.trim().is_empty())
        .cloned()
        .ok_or_else(|| CliError::Config {
            reason: t_with_params("bridge.executeNetworkNeedsKey", &[("key", key)]),
        })
}

/// 将远程错误映射为 CLI 配置错误。
///
/// `operation` 是 Bridge API 操作名；`error` 是远程错误；`retryable` 表示远端错误是否
/// 可重试。返回值保留错误分类，方便用户和测试判断失败原因。
fn remote_error(operation: &str, error: poem_remote::RemoteError, retryable: bool) -> CliError {
    CliError::Config {
        reason: t_with_params(
            "bridge.apiFailed",
            &[
                ("operation", operation),
                ("retryable", &retryable.to_string()),
                ("error", &error.to_string()),
            ],
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::thread;

    fn allow_remote(context: &mut CliContext) {
        context
            .config
            .insert("permissionMode".to_string(), "allow".to_string());
    }

    fn accept_with_deadline(listener: &TcpListener) -> TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    // Windows 接受继承了监听器非阻塞标志的套接字。
                    // 固定装置请求解析是阻塞的，但受显式 I/O 超时限制。
                    stream
                        .set_nonblocking(false)
                        .expect("Bridge fixture accepted socket must enter blocking mode");
                    stream
                        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                        .expect("Bridge fixture socket read timeout must be configurable");
                    stream
                        .set_write_timeout(Some(std::time::Duration::from_secs(5)))
                        .expect("Bridge fixture socket write timeout must be configurable");
                    return stream;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "timed out waiting for Bridge fixture request"
                    );
                    thread::sleep(std::time::Duration::from_millis(5));
                }
                Err(error) => panic!("Bridge fixture accept failed: {error}"),
            }
        }
    }

    #[test]
    fn bridge_status_uses_remote_bridge_model() {
        let context = CliContext::snapshot();
        let output = render_bridge(&context, None).unwrap();
        assert!(output.contains("bridge: plan"));
        assert!(output.contains("transport_model=poem-remote::RemoteBridge"));
        assert!(output.contains("executes_network=false"));
    }

    #[test]
    fn bridge_reconnect_is_not_pending() {
        let context = CliContext::snapshot();
        let error = render_bridge(&context, Some("reconnect")).unwrap_err();
        let output = error.to_string();
        assert!(output.contains("action=reconnect"));
        assert!(output.contains("state=reconnecting"));
        assert!(output.contains("blocked=bridge action requires"));
        assert!(output.contains("will not present a local RemoteBridge state-machine plan"));
    }

    #[test]
    fn bridge_attach_executes_real_register_when_explicitly_enabled() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut stream = accept_with_deadline(&listener);
            let mut request = [0u8; 4096];
            let size = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..size]);
            let normalized_request = request.to_ascii_lowercase();
            assert!(request.starts_with("POST /v1/environments/bridge "));
            assert!(normalized_request.contains("authorization: bearer test-token"));
            assert!(request.contains(r#""machine_name":"localhost""#));
            let body = r#"{"environment_id":"env-cli","environment_secret":"secret-cli"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });

        let mut context = CliContext::snapshot();
        allow_remote(&mut context);
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        context
            .config
            .insert("bridge.apiBaseUrl".to_string(), format!("http://{address}"));
        context
            .config
            .insert("bridge.accessToken".to_string(), "test-token".to_string());
        context
            .config
            .insert("bridge.id".to_string(), "bridge-1".to_string());
        let output = render_bridge(&context, Some("attach")).unwrap();
        assert!(output.contains("executes_network=true"));
        assert!(output.contains("api_action=register_environment"));
        assert!(output.contains("environment_id=env-cli"));
        assert!(output.contains("api_result=ok"));
        handle.join().unwrap();
    }

    #[test]
    fn bridge_heartbeat_executes_real_request_when_explicitly_enabled() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut stream = accept_with_deadline(&listener);
            let mut request = [0u8; 4096];
            let size = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..size]);
            let normalized_request = request.to_ascii_lowercase();
            assert!(request.starts_with("POST /v1/environments/env-cli/work/work-1/heartbeat "));
            assert!(normalized_request.contains("authorization: bearer session-token"));
            let body = r#"{"lease_extended":true,"state":"active"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });

        let mut context = CliContext::snapshot();
        allow_remote(&mut context);
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        context
            .config
            .insert("bridge.apiBaseUrl".to_string(), format!("http://{address}"));
        context
            .config
            .insert("bridge.accessToken".to_string(), "test-token".to_string());
        context
            .config
            .insert("bridge.environmentId".to_string(), "env-cli".to_string());
        context
            .config
            .insert("bridge.workId".to_string(), "work-1".to_string());
        context.config.insert(
            "bridge.sessionToken".to_string(),
            "session-token".to_string(),
        );
        let output = render_bridge(&context, Some("heartbeat")).unwrap();
        assert!(output.contains("executes_network=true"));
        assert!(output.contains("api_action=heartbeat_work"));
        assert!(output.contains("lease_extended=true"));
        assert!(output.contains("heartbeat_state=active"));
        handle.join().unwrap();
    }

    #[test]
    fn bridge_poll_executes_real_request_when_explicitly_enabled() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut stream = accept_with_deadline(&listener);
            let mut request = [0u8; 4096];
            let size = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..size]);
            let normalized_request = request.to_ascii_lowercase();
            assert!(request.starts_with("GET /v1/environments/env-cli/work/poll "));
            assert!(normalized_request.contains("authorization: bearer env-secret"));
            let body = r#"{"id":"work-1","environment_id":"env-cli","state":"pending","data":{"type":"session","id":"sess-1"},"secret":"session-token","created_at":"2026-01-01T00:00:00Z"}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });

        let mut context = CliContext::snapshot();
        allow_remote(&mut context);
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        context
            .config
            .insert("bridge.apiBaseUrl".to_string(), format!("http://{address}"));
        context
            .config
            .insert("bridge.accessToken".to_string(), "test-token".to_string());
        context
            .config
            .insert("bridge.environmentId".to_string(), "env-cli".to_string());
        context.config.insert(
            "bridge.environmentSecret".to_string(),
            "env-secret".to_string(),
        );
        let output = render_bridge(&context, Some("poll")).unwrap();
        assert!(output.contains("executes_network=true"));
        assert!(output.contains("api_action=poll_for_work"));
        assert!(output.contains("work_id=work-1"));
        assert!(output.contains("work_session_id=sess-1"));
        handle.join().unwrap();
    }

    #[test]
    fn bridge_ack_executes_real_request_when_explicitly_enabled() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut stream = accept_with_deadline(&listener);
            let mut request = [0u8; 4096];
            let size = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..size]);
            let normalized_request = request.to_ascii_lowercase();
            assert!(request.starts_with("POST /v1/environments/env-cli/work/work-1/ack "));
            assert!(normalized_request.contains("authorization: bearer session-token"));
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });

        let mut context = CliContext::snapshot();
        allow_remote(&mut context);
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        context
            .config
            .insert("bridge.apiBaseUrl".to_string(), format!("http://{address}"));
        context
            .config
            .insert("bridge.accessToken".to_string(), "test-token".to_string());
        context
            .config
            .insert("bridge.environmentId".to_string(), "env-cli".to_string());
        context
            .config
            .insert("bridge.workId".to_string(), "work-1".to_string());
        context.config.insert(
            "bridge.sessionToken".to_string(),
            "session-token".to_string(),
        );
        let output = render_bridge(&context, Some("ack")).unwrap();
        assert!(output.contains("executes_network=true"));
        assert!(output.contains("api_action=acknowledge_work"));
        assert!(output.contains("work_id=work-1"));
        handle.join().unwrap();
    }

    #[test]
    fn bridge_archive_executes_real_request_when_explicitly_enabled() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut stream = accept_with_deadline(&listener);
            let mut request = [0u8; 4096];
            let size = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..size]);
            let normalized_request = request.to_ascii_lowercase();
            assert!(request.starts_with("POST /v1/sessions/sess-1/archive "));
            assert!(normalized_request.contains("authorization: bearer test-token"));
            stream
                .write_all(b"HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });

        let mut context = CliContext::snapshot();
        allow_remote(&mut context);
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        context
            .config
            .insert("bridge.apiBaseUrl".to_string(), format!("http://{address}"));
        context
            .config
            .insert("bridge.accessToken".to_string(), "test-token".to_string());
        context
            .config
            .insert("bridge.sessionId".to_string(), "sess-1".to_string());
        let output = render_bridge(&context, Some("archive")).unwrap();
        assert!(output.contains("executes_network=true"));
        assert!(output.contains("api_action=archive_session"));
        assert!(output.contains("archive_session_id=sess-1"));
        handle.join().unwrap();
    }

    #[test]
    fn bridge_reconnect_executes_real_request_when_explicitly_enabled() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let mut stream = accept_with_deadline(&listener);
            let mut request = [0u8; 4096];
            let size = stream.read(&mut request).unwrap();
            let request = String::from_utf8_lossy(&request[..size]);
            let normalized_request = request.to_ascii_lowercase();
            assert!(request.starts_with("POST /v1/environments/env-cli/bridge/reconnect "));
            assert!(normalized_request.contains("authorization: bearer test-token"));
            assert!(request.contains(r#""session_id":"session-001""#));
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });

        let mut context = CliContext::snapshot();
        allow_remote(&mut context);
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        context
            .config
            .insert("bridge.apiBaseUrl".to_string(), format!("http://{address}"));
        context
            .config
            .insert("bridge.accessToken".to_string(), "test-token".to_string());
        context
            .config
            .insert("bridge.environmentId".to_string(), "env-cli".to_string());
        context
            .config
            .insert("bridge.sessionId".to_string(), "session-001".to_string());
        let output = render_bridge(&context, Some("reconnect")).unwrap();
        assert!(output.contains("executes_network=true"));
        assert!(output.contains("api_action=reconnect_session"));
        assert!(output.contains("environment_id=env-cli"));
        handle.join().unwrap();
    }

    #[test]
    fn bridge_network_requires_explicit_credentials() {
        let mut context = CliContext::snapshot();
        allow_remote(&mut context);
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        let error = render_bridge(&context, Some("attach")).unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
    }

    #[test]
    fn bridge_network_requires_explicit_permission_before_credentials_or_http() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        context.config.insert(
            "bridge.apiBaseUrl".to_string(),
            "http://127.0.0.1:1".to_string(),
        );
        context
            .config
            .insert("bridge.accessToken".to_string(), "unused".to_string());
        let error = render_bridge(&context, Some("attach")).unwrap_err();
        assert!(matches!(error, CliError::Config { .. }));
        assert_eq!(
            permission_from_context(&context).mode,
            RemotePermissionMode::Ask
        );
    }

    #[test]
    fn remote_setup_reports_preconditions() {
        let context = CliContext::snapshot();
        let output = render_remote_setup(&context, Some("check")).unwrap();
        assert!(output.contains("remote-setup: plan"));
        assert!(output.contains("session_id=<none>"));
        assert!(output.contains("missing=session_id,auth,network"));
        assert!(
            output.contains("register_client=poem-remote::BridgeApiClient::register_environment")
        );
    }

    #[test]
    fn remote_setup_ready_when_network_and_auth_are_explicit() {
        let mut context = CliContext::snapshot();
        context
            .config
            .insert("bridge.executeNetwork".to_string(), "true".to_string());
        context
            .config
            .insert("bridge.accessToken".to_string(), "test-token".to_string());
        context
            .config
            .insert("bridge.sessionId".to_string(), "session-001".to_string());
        let output = render_remote_setup(&context, Some("check")).unwrap();
        assert!(output.contains("ready=true"));
        assert!(output.contains("missing=<none>"));
    }
}
