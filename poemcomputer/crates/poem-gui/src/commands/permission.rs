//! 权限处理命令。

use crate::error::GuiError;
use parking_lot::Mutex;
use poem_i18n::t_with_params;
use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::oneshot;

/// 权限请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRequest {
    /// 请求 ID。
    pub id: String,
    /// 工具名称。
    #[serde(rename = "toolName")]
    pub tool_name: String,
    /// 参数。
    pub parameters: serde_json::Value,
    /// 原因。
    pub reason: String,
    /// 请求标识符。
    #[serde(rename = "requestId")]
    pub request_id: String,
    /// 发起请求的子 Agent worker；主查询为空。
    #[serde(rename = "workerName")]
    pub worker_name: Option<String>,
    /// 工具建议的权限规则更新 JSON。
    #[serde(rename = "permissionUpdatesJson")]
    pub permission_updates_json: Option<String>,
    /// 与 TUI 相同的风险等级。
    #[serde(rename = "riskLevel")]
    pub risk_level: String,
    /// 当前请求实际支持的决策，避免 UI 展示无效授权作用域。
    #[serde(rename = "supportedDecisions")]
    pub supported_decisions: Vec<String>,
    /// suggestion 规则目标来源。
    #[serde(rename = "permissionUpdateDestinations")]
    pub permission_update_destinations: Vec<String>,
    /// Shell 权限弹窗可编辑的默认永久规则。
    #[serde(rename = "suggestedAlwaysRule")]
    pub suggested_always_rule: Option<String>,
    /// 后端根据标准权限引擎生成的诊断。
    pub diagnostics: PermissionDiagnostics,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PermissionDiagnostics {
    #[serde(rename = "updateDiff")]
    pub update_diff: Vec<PermissionUpdateDiagnostic>,
    #[serde(rename = "existingRules")]
    pub existing_rules: Vec<PermissionRuleDiagnostic>,
    #[serde(rename = "shadowedRules")]
    pub shadowed_rules: Vec<PermissionShadowDiagnostic>,
    #[serde(rename = "managedRulesOnly")]
    pub managed_rules_only: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionUpdateDiagnostic {
    pub operation: String,
    pub behavior: Option<String>,
    pub destination: String,
    pub rules: Vec<String>,
    pub directories: Vec<String>,
    pub mode: Option<String>,
    pub persistent: bool,
    /// 当前托管策略下该更新是否会实际参与权限计算。
    pub effective: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionRuleDiagnostic {
    pub rule: String,
    pub behavior: String,
    pub source: String,
    #[serde(rename = "sourcePath")]
    pub source_path: Option<String>,
    #[serde(rename = "matchesRequest")]
    pub matches_request: bool,
    /// 当前托管策略下该规则是否实际参与权限计算。
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionShadowDiagnostic {
    pub rule: String,
    pub reason: String,
    #[serde(rename = "shadowedBy")]
    pub shadowed_by: String,
    #[serde(rename = "shadowedBySource")]
    pub shadowed_by_source: String,
    pub fix: String,
}

/// 权限响应。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionResponse {
    /// 决策。
    pub decision: String,
    /// 拒绝原因或用户补充说明。
    pub feedback: Option<String>,
    /// 用户确认或编辑后的 shell 永久规则内容。
    #[serde(rename = "editedRule")]
    pub edited_rule: Option<String>,
}

/// 等待响应的权限请求。
struct PendingPermission {
    request: PermissionRequest,
    session_id: Option<String>,
    working_directory: std::path::PathBuf,
    config_overrides: poem_config::ConfigOverrides,
    response_tx: PermissionResponseSender,
}

/// 统一发送器：Tokio（异步路径 `request_permission_with_event`）或
/// std::sync::mpsc（同步阻塞路径 `request_permission_blocking`）。
/// 避免 `handle_permission_response` 需要知道是哪种通道。
enum PermissionResponseSender {
    Tokio(oneshot::Sender<PermissionResponse>),
    Std(std::sync::mpsc::Sender<PermissionResponse>),
}

impl PermissionResponseSender {
    fn send(self, response: PermissionResponse) {
        match self {
            Self::Tokio(sender) => {
                let _ = sender.send(response);
            }
            Self::Std(sender) => {
                let _ = sender.send(response);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PendingPermissionSnapshot {
    pub request: PermissionRequest,
    pub session_id: Option<String>,
    pub working_directory: std::path::PathBuf,
}

/// 全局权限请求存储。
static PENDING_PERMISSIONS: once_cell::sync::Lazy<Arc<Mutex<Vec<PendingPermission>>>> =
    once_cell::sync::Lazy::new(|| Arc::new(Mutex::new(Vec::new())));

/// Computer Use 宿主工具的前缀（插件 `computer-use` 的 MCP 服务）。
const COMPUTER_USE_TOOL_PREFIX: &str = "mcp__plugin_computer-use_computer-use-host__";

/// 已在弹窗中选择“本会话允许”的会话集合。只存在内存里，不写任何规则。
static COMPUTER_USE_SESSION_ALLOW: once_cell::sync::Lazy<Mutex<std::collections::HashSet<String>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(std::collections::HashSet::new()));

fn is_computer_use_tool(tool_name: &str) -> bool {
    tool_name.starts_with(COMPUTER_USE_TOOL_PREFIX)
}

fn computer_use_session_allowed(session_id: Option<&str>, tool_name: &str) -> bool {
    is_computer_use_tool(tool_name)
        && session_id.is_some_and(|id| COMPUTER_USE_SESSION_ALLOW.lock().contains(id))
}

impl Display for GuiError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.detail)
    }
}

fn permission_error(code: &str, message_key: &str, detail: impl Into<String>) -> GuiError {
    GuiError::coded(code, message_key, detail)
}

fn cancelled_permission_error() -> GuiError {
    permission_error(
        "gui.permission.cancelled",
        "gui.permission.resolveFailed",
        "permission request cancelled",
    )
}

fn timed_out_permission_error(timeout_secs: u64) -> GuiError {
    permission_error(
        "gui.permission.timed_out",
        "gui.permission.resolveFailed",
        format!("permission request timed out after {timeout_secs} seconds"),
    )
}

/// 保留未更改的 GUI 桥接器消费的旧版回调令牌。
fn permission_error_string(error: GuiError) -> String {
    match error.code.as_str() {
        "gui.permission.cancelled" => "cancelled".to_string(),
        "gui.permission.timed_out" => "timed_out".to_string(),
        _ => error.to_string(),
    }
}

/// 创建权限请求并发送事件到前端。
pub async fn request_permission_with_event(
    app_handle: &AppHandle,
    tool_name: String,
    parameters: serde_json::Value,
    reason: String,
) -> Result<String, GuiError> {
    let config = crate::commands::config::try_load_config_internal().map_err(|error| {
        permission_error(
            "gui.permission.config_invalid",
            "gui.permission.resolveFailed",
            error,
        )
    })?;
    if let Some(response) = configured_permission_response(
        std::path::Path::new(&config.working_directory),
        &tool_name,
        &parameters,
    )
    .map_err(|error| {
        permission_error(
            "gui.permission.config_invalid",
            "gui.permission.resolveFailed",
            error,
        )
    })? {
        return Ok(response.decision);
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    let id = uuid::Uuid::new_v4().to_string();

    let (tx, rx) = oneshot::channel();

    let request = PermissionRequest {
        id,
        tool_name: tool_name.clone(),
        parameters: parameters.clone(),
        reason: reason.clone(),
        request_id: request_id.clone(),
        worker_name: None,
        permission_updates_json: None,
        risk_level: permission_risk_level(&tool_name, &reason),
        supported_decisions: supported_permission_decisions(&tool_name, None, &parameters),
        permission_update_destinations: Vec::new(),
        suggested_always_rule: suggested_always_rule(&tool_name, None, &parameters),
        diagnostics: PermissionDiagnostics::default(),
    };

    let event_payload = serde_json::json!({
        "id": request.id,
        "requestId": request.request_id,
        "workerName": request.worker_name,
        "toolName": request.tool_name,
        "requiresInteraction": true,
        "reason": request.reason,
        "parameters": request.parameters,
        "permissionUpdatesJson": request.permission_updates_json,
        "riskLevel": request.risk_level,
        "supportedDecisions": request.supported_decisions,
        "permissionUpdateDestinations": request.permission_update_destinations,
        "suggestedAlwaysRule": request.suggested_always_rule,
    });

    // 存储等待响应的请求
    PENDING_PERMISSIONS.lock().push(PendingPermission {
        request: request.clone(),
        session_id: None,
        working_directory: std::path::PathBuf::from(&config.working_directory),
        config_overrides: poem_config::ConfigOverrides::default(),
        response_tx: PermissionResponseSender::Tokio(tx),
    });

    // 发送权限请求事件到前端
    app_handle
        .emit("permission-request", event_payload)
        .map_err(|error| {
            permission_error(
                "gui.permission.event_emit_failed",
                "gui.permission.resolveFailed",
                format!("Failed to emit permission request: {error}"),
            )
            .source("tauri")
        })?;

    // 等待响应
    let decision = rx.await.map_err(|_| cancelled_permission_error())?;

    Ok(decision.decision)
}

/// 同步等待权限请求，供阻塞工具执行线程调用。
///
/// `timeout_secs` 是等待用户响应的超时秒数。超时或取消时返回错误字符串，
/// 调用方应据此细分反馈给模型（"取消"或"超时"），而非统一告知"权限系统拦截"。
/// 离开等待(允许、拒绝、超时、取消、被配置自动处理)时,统一把手机上的这张权限卡片撤掉。
struct MobilePermissionGuard(String);
impl Drop for MobilePermissionGuard {
    fn drop(&mut self) {
        crate::mobile_relay::clear_permission(&self.0);
    }
}

pub fn request_permission_blocking(
    app_handle: &AppHandle,
    session_id: Option<String>,
    tool_use_id: String,
    tool_name: String,
    parameters: serde_json::Value,
    reason: String,
    permission_updates_json: Option<String>,
    worker_name: Option<String>,
    working_directory: &std::path::Path,
    session_rules: Vec<poem_permission::PermissionRuleValue>,
    // `None` waits until the user answers (or the request is cancelled); there is no timeout.
    timeout_secs: Option<u64>,
    config_overrides: poem_config::ConfigOverrides,
) -> Result<PermissionResponse, String> {
    request_permission_blocking_inner(
        app_handle,
        session_id,
        tool_use_id,
        tool_name,
        parameters,
        reason,
        permission_updates_json,
        worker_name,
        working_directory,
        session_rules,
        timeout_secs,
        config_overrides,
        false,
    )
}

/// MCP 沙箱外运行授权专用：必须由用户在弹窗中明确点击。
/// 不经过配置自动裁决（完全访问模式、预设、allow 规则都不能代替用户同意），
/// 也不会在等待期间被配置变更自动放行；只提供 允许/拒绝 两个选项。
pub fn request_user_consent_blocking(
    app_handle: &AppHandle,
    request_id: String,
    tool_name: String,
    parameters: serde_json::Value,
    reason: String,
    working_directory: &std::path::Path,
) -> Result<PermissionResponse, String> {
    request_permission_blocking_inner(
        app_handle,
        None,
        request_id,
        tool_name,
        parameters,
        reason,
        None,
        None,
        working_directory,
        Vec::new(),
        None,
        Default::default(),
        true,
    )
}

#[allow(clippy::too_many_arguments)]
fn request_permission_blocking_inner(
    app_handle: &AppHandle,
    session_id: Option<String>,
    tool_use_id: String,
    tool_name: String,
    parameters: serde_json::Value,
    reason: String,
    permission_updates_json: Option<String>,
    worker_name: Option<String>,
    working_directory: &std::path::Path,
    session_rules: Vec<poem_permission::PermissionRuleValue>,
    timeout_secs: Option<u64>,
    config_overrides: poem_config::ConfigOverrides,
    force_interactive: bool,
) -> Result<PermissionResponse, String> {
    let request_id = tool_use_id.clone();
    let mut config_revision =
        poem_config::permission_config_fingerprint(working_directory, &config_overrides);
    let mut seen_override_revision = poem_gui_core::runtime::session_permission_override_revision();

    // This function is also used by legacy GUI event paths which do not pass
    // through poem-gui-core's resolver. Evaluate the authoritative shared
    // configuration here as a second enforcement boundary so those paths
    // cannot prompt for an already allowlisted operation or bypass a deny rule.
    // 强制交互（MCP 授权）时跳过：授权必须来自用户的显式点击。
    if !force_interactive {
        match configured_permission_response_for_session(
            session_id.as_deref(),
            working_directory,
            &tool_name,
            &parameters,
            &config_overrides,
        ) {
            Ok(Some(response)) => return Ok(response),
            Ok(None) => {}
            Err(error) => {
                return Ok(PermissionResponse {
                    decision: "deny".to_string(),
                    feedback: Some(format!(
                        "permission configuration could not be loaded; request denied: {error}"
                    )),
                    edited_rule: None,
                });
            }
        }
    }

    let id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = std::sync::mpsc::channel();

    let permission_update_destinations =
        permission_update_destinations(permission_updates_json.as_deref());
    let diagnostics = build_permission_diagnostics(
        working_directory,
        &tool_name,
        &parameters,
        permission_updates_json.as_deref(),
        session_rules,
    );
    let request = PermissionRequest {
        id,
        tool_name: tool_name.clone(),
        parameters: parameters.clone(),
        reason: reason.clone(),
        request_id: request_id.clone(),
        worker_name: worker_name.clone(),
        permission_updates_json: permission_updates_json.clone(),
        risk_level: if force_interactive {
            "high".to_string()
        } else {
            permission_risk_level(&tool_name, &reason)
        },
        supported_decisions: if force_interactive {
            vec!["allow".to_string(), "deny".to_string()]
        } else {
            with_session_always_allow(
                supported_permission_decisions(
                    &tool_name,
                    permission_updates_json.as_deref(),
                    &parameters,
                ),
                session_id
                    .as_deref()
                    .is_some_and(|id| !id.trim().is_empty()),
            )
        },
        permission_update_destinations,
        suggested_always_rule: suggested_always_rule(
            &tool_name,
            permission_updates_json.as_deref(),
            &parameters,
        ),
        diagnostics,
    };

    PENDING_PERMISSIONS.lock().push(PendingPermission {
        request: request.clone(),
        session_id: session_id.clone(),
        working_directory: working_directory.to_path_buf(),
        config_overrides: config_overrides.clone(),
        response_tx: PermissionResponseSender::Std(tx),
    });
    eprintln!(
        "[gui-permission] STORED pending request_id={} tool_use_id={} tool_name={}",
        request_id, request_id, tool_name
    );
    // The synchronous resolver is used by MCP tool calls running in a worker
    // thread. Unlike the protocol event path, it does not produce a
    // PermissionRequested event automatically. Notify the GUI explicitly so
    // the pending request is rendered and can unblock this thread.
    let permission_payload = serde_json::json!({
        "id": request.id,
        "requestId": request.request_id,
        "toolUseId": request.request_id,
        "sessionId": session_id,
        "workerName": request.worker_name,
        "toolName": request.tool_name,
        "requiresInteraction": true,
        "reason": request.reason,
        "parameters": request.parameters,
        "toolInputJson": serde_json::to_string(&request.parameters).unwrap_or_default(),
        "permissionUpdatesJson": request.permission_updates_json,
        "riskLevel": request.risk_level,
        "supportedDecisions": request.supported_decisions,
        "permissionUpdateDestinations": request.permission_update_destinations,
        "suggestedAlwaysRule": request.suggested_always_rule,
        "diagnostics": request.diagnostics,
    });
    // 手机也要看到这个权限请求(没连手机时什么都不做);撤销在每个出口统一做。
    // 明确标记来源和可用决策,手机不再靠字段推断:origin=gui 走 GUI 权限接口;decisions 是该请求真正支持的选项。
    let mut mobile_payload = permission_payload.clone();
    if let Some(obj) = mobile_payload.as_object_mut() {
        obj.insert("origin".into(), serde_json::json!("gui"));
        obj.insert(
            "decisions".into(),
            serde_json::json!(request.supported_decisions),
        );
    }
    crate::mobile_relay::publish_permission(&request_id, &tool_name, &mobile_payload);
    let _mobile_permission_guard = MobilePermissionGuard(request_id.clone());
    if let Err(error) = app_handle.emit("permission-request", permission_payload) {
        eprintln!(
            "[gui-permission] failed to emit permission request request_id={} error={}",
            request_id, error
        );
    }
    let deadline =
        timeout_secs.map(|secs| std::time::Instant::now() + std::time::Duration::from_secs(secs));
    loop {
        let revision =
            poem_config::permission_config_fingerprint(working_directory, &config_overrides);
        let override_revision = poem_gui_core::runtime::session_permission_override_revision();
        if revision != config_revision || override_revision != seen_override_revision {
            config_revision = revision;
            seen_override_revision = override_revision;
            if force_interactive {
                continue;
            }
            if let Some(response) = reevaluate_pending_permission(
                &request_id,
                session_id.as_deref(),
                working_directory,
                &tool_name,
                &parameters,
                &config_overrides,
            ) {
                let _ = app_handle.emit(
                    "query-event",
                    serde_json::json!({
                        "type": "permission_response", "sessionId": session_id,
                        "toolUseId": request_id, "behavior": response.decision,
                    }),
                );
                return Ok(response);
            }
        }
        // Poll in short slices so config changes and cancellation are still noticed.
        let slice = std::time::Duration::from_millis(250);
        let wait = match deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    let secs = timeout_secs.unwrap_or_default();
                    eprintln!(
                        "[gui-permission] TIMEOUT request_id={} timeout_secs={}",
                        request_id, secs
                    );
                    remove_pending_permission_request(&request_id);
                    return Err(permission_error_string(timed_out_permission_error(secs)));
                }
                remaining.min(slice)
            }
            None => slice,
        };
        match rx.recv_timeout(wait) {
            Ok(decision) => {
                eprintln!(
                    "[gui-permission] RESOLVED request_id={} decision={}",
                    request_id, decision.decision
                );
                return Ok(decision);
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // recv_timeout 等待完整的 `remaining` 时间而没有消息。
                // 重新检查截止时间而不是立即返回：这使循环真正迭代化，
                // 并容忍 recv_timeout 窗口和截止时间之间的任何微小时钟偏差。
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                eprintln!("[gui-permission] CHANNEL CLOSED request_id={}", request_id);
                remove_pending_permission_request(&request_id);
                return Err(permission_error_string(cancelled_permission_error()));
            }
        }
    }
}

fn reevaluate_pending_permission(
    request_id: &str,
    session_id: Option<&str>,
    working_directory: &std::path::Path,
    tool_name: &str,
    parameters: &serde_json::Value,
    overrides: &poem_config::ConfigOverrides,
) -> Option<PermissionResponse> {
    let response = match configured_permission_response_for_session(
        session_id,
        working_directory,
        tool_name,
        parameters,
        overrides,
    ) {
        Ok(response) => response?,
        Err(error) => PermissionResponse {
            decision: "deny".into(),
            feedback: Some(error),
            edited_rule: None,
        },
    };
    // Claim under the same lock as user submission. An already submitted
    // response wins and remains available on the original response channel.
    let mut pending = PENDING_PERMISSIONS.lock();
    let index = pending
        .iter()
        .position(|entry| entry.request.request_id == request_id)?;
    pending.remove(index);
    Some(response)
}

fn configured_permission_response(
    working_directory: &std::path::Path,
    tool_name: &str,
    parameters: &serde_json::Value,
) -> Result<Option<PermissionResponse>, String> {
    configured_permission_response_with_overrides(
        working_directory,
        tool_name,
        parameters,
        &poem_config::ConfigOverrides::default(),
    )
}

fn configured_permission_response_with_overrides(
    working_directory: &std::path::Path,
    tool_name: &str,
    parameters: &serde_json::Value,
    config_overrides: &poem_config::ConfigOverrides,
) -> Result<Option<PermissionResponse>, String> {
    configured_permission_response_for_session(
        None,
        working_directory,
        tool_name,
        parameters,
        config_overrides,
    )
}

/// 与全局配置判定相同，但会话级档位覆盖（进程内、不落盘）优先于全局档位。
/// 显式拒绝规则与 dontAsk 仍然优先于覆盖。
fn configured_permission_response_for_session(
    session_id: Option<&str>,
    working_directory: &std::path::Path,
    tool_name: &str,
    parameters: &serde_json::Value,
    config_overrides: &poem_config::ConfigOverrides,
) -> Result<Option<PermissionResponse>, String> {
    let resolved = poem_config::load_runtime_config(
        working_directory,
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        config_overrides.clone(),
    )
    .map_err(|error| error.to_string())?;
    let input_json = serde_json::to_string(parameters).map_err(|error| error.to_string())?;
    let effect = poem_permission::evaluate_permission_rules(
        &resolved.project.permissions.allow,
        &resolved.project.permissions.deny,
        &resolved.project.permissions.ask,
        tool_name,
        Some(&input_json),
    );
    let decision = if effect == Some(poem_permission::PermissionEffect::Deny) {
        "deny"
    } else if computer_use_session_allowed(session_id, tool_name) {
        "allow"
    } else if poem_cli::permission_presets::is_dont_ask_mode(&resolved.project.permission_mode) {
        if effect == Some(poem_permission::PermissionEffect::Allow) {
            "allow"
        } else {
            "deny"
        }
    } else if let Some(level) = session_id
        .and_then(poem_gui_core::runtime::session_permission_override)
        .map(|value| value.level)
    {
        if level == "full_access" {
            "allow"
        } else {
            match poem_cli::permission_presets::preset_behavior(
                &level,
                tool_name,
                parameters,
                working_directory,
            ) {
                poem_protocol::PermissionBehavior::Allow => "allow",
                poem_protocol::PermissionBehavior::Deny => "deny",
                poem_protocol::PermissionBehavior::Ask => return Ok(None),
            }
        }
    } else if poem_cli::permission_presets::has_full_access(
        &resolved.project.permission_mode,
        resolved.project.sandbox.as_ref(),
    ) {
        "allow"
    } else if let Some(preset) =
        poem_cli::permission_presets::preset_name(resolved.project.sandbox.as_ref())
    {
        match poem_cli::permission_presets::preset_behavior(
            preset,
            tool_name,
            parameters,
            working_directory,
        ) {
            poem_protocol::PermissionBehavior::Allow => "allow",
            poem_protocol::PermissionBehavior::Deny => "deny",
            poem_protocol::PermissionBehavior::Ask => return Ok(None),
        }
    } else {
        match effect {
            Some(poem_permission::PermissionEffect::Allow) => "allow",
            Some(poem_permission::PermissionEffect::Deny) => "deny",
            _ => return Ok(None),
        }
    };
    let feedback = "resolved by current permission configuration";
    Ok(Some(PermissionResponse {
        decision: decision.to_string(),
        feedback: Some(feedback.to_string()),
        edited_rule: None,
    }))
}

/// 该会话是否有等待用户审批的权限请求（用于查询空闲超时暂停计时）。
pub fn has_pending_permission_for_session(session_id: &str) -> bool {
    PENDING_PERMISSIONS.lock().iter().any(|pending| {
        pending.session_id.as_deref() == Some(session_id) || is_global_consent_request(pending)
    })
}

/// MCP 沙箱外运行授权由全局守卫发起，不绑定会话；它阻塞的是正在运行的查询，
/// 所以任何查询在它挂起期间都应暂停超时计时，并在终止时一并撤销。
fn is_global_consent_request(pending: &PendingPermission) -> bool {
    pending.session_id.is_none()
        && pending
            .request
            .request_id
            .starts_with(MCP_CONSENT_REQUEST_PREFIX)
}

/// MCP 授权请求 ID 前缀，供提示器与超时逻辑共用。
pub const MCP_CONSENT_REQUEST_PREFIX: &str = "mcp-consent:";

/// 查询终止时撤销该会话遗留的权限请求；丢弃发送端会让等待方得到“已取消”，
/// 避免 UI 已结束而后台仍挂着审批。
pub fn cancel_pending_permissions_for_session(session_id: &str) {
    PENDING_PERMISSIONS.lock().retain(|pending| {
        pending.session_id.as_deref() != Some(session_id) && !is_global_consent_request(pending)
    });
}

fn remove_pending_permission_request(request_id: &str) {
    PENDING_PERMISSIONS
        .lock()
        .retain(|pending| pending.request.request_id != request_id);
}

/// 创建权限请求（供内部使用）。
pub async fn request_permission(
    tool_name: String,
    parameters: serde_json::Value,
    reason: String,
) -> Result<String, GuiError> {
    let config = crate::commands::config::try_load_config_internal().map_err(|error| {
        permission_error(
            "gui.permission.config_invalid",
            "gui.permission.resolveFailed",
            error,
        )
    })?;
    if let Some(response) = configured_permission_response(
        std::path::Path::new(&config.working_directory),
        &tool_name,
        &parameters,
    )
    .map_err(|error| {
        permission_error(
            "gui.permission.config_invalid",
            "gui.permission.resolveFailed",
            error,
        )
    })? {
        return Ok(response.decision);
    }
    let request_id = uuid::Uuid::new_v4().to_string();
    let id = uuid::Uuid::new_v4().to_string();

    let (tx, rx) = oneshot::channel();

    let request = PermissionRequest {
        id,
        tool_name: tool_name.clone(),
        parameters: parameters.clone(),
        reason: reason.clone(),
        request_id: request_id.clone(),
        worker_name: None,
        permission_updates_json: None,
        risk_level: permission_risk_level(&tool_name, &reason),
        supported_decisions: supported_permission_decisions(&tool_name, None, &parameters),
        permission_update_destinations: Vec::new(),
        suggested_always_rule: suggested_always_rule(&tool_name, None, &parameters),
        diagnostics: PermissionDiagnostics::default(),
    };

    // 存储等待响应的请求
    PENDING_PERMISSIONS.lock().push(PendingPermission {
        request,
        session_id: None,
        working_directory: std::path::PathBuf::from(&config.working_directory),
        config_overrides: poem_config::ConfigOverrides::default(),
        response_tx: PermissionResponseSender::Tokio(tx),
    });

    // 等待响应
    let decision = rx.await.map_err(|_| cancelled_permission_error())?;

    Ok(decision.decision)
}

pub fn list_pending_permission_requests() -> Vec<serde_json::Value> {
    PENDING_PERMISSIONS
        .lock()
        .iter()
        .map(|pending| {
            serde_json::json!({
                "id": pending.request.id,
                "requestId": pending.request.request_id,
                "toolName": pending.request.tool_name,
                "requiresInteraction": true,
                "reason": pending.request.reason,
                "parameters": pending.request.parameters,
                "permissionUpdatesJson": pending.request.permission_updates_json,
                "riskLevel": pending.request.risk_level,
                "supportedDecisions": pending.request.supported_decisions,
                "permissionUpdateDestinations": pending.request.permission_update_destinations,
                "suggestedAlwaysRule": pending.request.suggested_always_rule,
                "diagnostics": pending.request.diagnostics,
                "sessionId": pending.session_id,
            })
        })
        .collect()
}

pub fn pending_permission_request(request_id: &str) -> Option<PendingPermissionSnapshot> {
    PENDING_PERMISSIONS
        .lock()
        .iter()
        .find(|pending| pending.request.request_id == request_id)
        .map(|pending| PendingPermissionSnapshot {
            request: pending.request.clone(),
            session_id: pending.session_id.clone(),
            working_directory: pending.working_directory.clone(),
        })
}

pub fn validate_permission_response(
    request_id: &str,
    response: &PermissionResponse,
) -> Result<(), GuiError> {
    let pending = pending_permission_request(request_id).ok_or_else(|| {
        permission_error(
            "gui.permission.request_missing",
            "gui.permission.invalidResponse",
            t_with_params(
                "gui.permissionUnknownResolvedOrExpired",
                &[("requestId", request_id)],
            ),
        )
    })?;
    if pending
        .request
        .supported_decisions
        .iter()
        .any(|supported| supported == &response.decision)
    {
        validate_edited_shell_rule(&pending.request, response)
    } else {
        Err(permission_error(
            "gui.permission.invalid_decision",
            "gui.permission.invalidResponse",
            t_with_params(
                "gui.permissionDecisionNotSupported",
                &[
                    ("requestId", request_id),
                    ("decision", &response.decision),
                    ("allowed", &pending.request.supported_decisions.join(",")),
                ],
            ),
        ))
    }
}

/// 处理权限响应（内部使用）
pub fn handle_permission_response(
    request_id: String,
    response: PermissionResponse,
) -> Result<Vec<String>, GuiError> {
    validate_permission_response(&request_id, &response)?;
    let (request, workspace, overrides) = {
        let pending = PENDING_PERMISSIONS.lock();
        let pending = pending
            .iter()
            .find(|item| item.request.request_id == request_id)
            .ok_or_else(|| {
                permission_error(
                    "gui.permission.request_missing",
                    "gui.permission.invalidResponse",
                    "permission request expired",
                )
            })?;
        (
            pending.request.clone(),
            pending.working_directory.clone(),
            pending.config_overrides.clone(),
        )
    };
    if response.decision == "apply_suggestions"
        && let Some(permission_updates_json) = request.permission_updates_json.as_deref()
    {
        let persisted = persist_permission_updates_for_context(
            &workspace,
            &overrides,
            permission_updates_json,
        )?;
        let destinations = permission_update_destinations(Some(permission_updates_json));
        if destinations
            .iter()
            .any(|destination| destination != "session")
            && !persisted
        {
            return Err(permission_error(
                "gui.permission.persistence_failed",
                "gui.permission.resolveFailed",
                t_with_params(
                    "gui.permissionSuggestionContainsPersistenceTargetButNoRulesWritten",
                    &[],
                ),
            ));
        }
    } else if response.decision == "allow_session"
        && is_computer_use_tool(&request.tool_name)
        && let Some(session_id) = pending_session_id(&request_id)
    {
        COMPUTER_USE_SESSION_ALLOW.lock().insert(session_id);
    } else if response.decision == "always_allow"
        && response.edited_rule.is_none()
        && let Some(session_id) = pending_session_id(&request_id)
    {
        // 弹窗里的“始终允许”只对当前会话生效：自动同意该会话之后的所有权限请求，
        // 只存在于内存，不写任何持久规则；显式拒绝规则与 dontAsk 仍然优先。
        poem_gui_core::runtime::set_session_permission_override(
            &session_id,
            Some(poem_gui_core::runtime::SessionPermissionOverride {
                level: "full_access".into(),
                preset_id: "full_access".into(),
            }),
        );
    } else if response.decision == "always_allow"
        && !persist_always_allow_rule_for_request(
            &request,
            response.edited_rule.as_deref(),
            &workspace,
            &overrides,
        )?
    {
        return Err(permission_error(
            "gui.permission.persistence_failed",
            "gui.permission.resolveFailed",
            t_with_params("gui.permanentPermissionRuleNotPersistedTryAllowOnce", &[]),
        ));
    }

    let mut pending = PENDING_PERMISSIONS.lock();
    let index = pending
        .iter()
        .position(|item| item.request.request_id == request_id)
        .ok_or_else(|| {
            permission_error(
                "gui.permission.request_missing",
                "gui.permission.invalidResponse",
                t_with_params(
                    "gui.permissionRequestResolvedOrCancelledDuringSubmit",
                    &[("requestId", &request_id)],
                ),
            )
        })?;
    let pending_perm = pending.remove(index);
    // Other pending requests re-evaluate their own workspace policy. Never
    // forward a decision to a different session, worker or command by text.
    let resolved_request_ids = vec![pending_perm.request.request_id.clone()];
    let _ = pending_perm.response_tx.send(response);
    Ok(resolved_request_ids)
}

/// 挂起请求所属的会话（全局请求，如 MCP 授权，没有会话）。
fn pending_session_id(request_id: &str) -> Option<String> {
    PENDING_PERMISSIONS
        .lock()
        .iter()
        .find(|item| item.request.request_id == request_id)
        .and_then(|item| item.session_id.clone())
        .filter(|id| !id.trim().is_empty())
}

fn persist_always_allow_rule_for_request(
    request: &PermissionRequest,
    edited_rule: Option<&str>,
    workspace: &std::path::Path,
    overrides: &poem_config::ConfigOverrides,
) -> Result<bool, GuiError> {
    if edited_rule.is_none() {
        if let Some(updates) = request.permission_updates_json.as_deref() {
            if persist_permission_updates_for_context(workspace, overrides, updates)? {
                return Ok(true);
            }
        }
    }
    let content = edited_rule
        .map(str::to_string)
        .or_else(|| webfetch_domain_permission_pattern(request))
        .or_else(|| permission_request_command(request).map(str::to_string));
    let updates = serde_json::json!([{
        "type":"addRules", "rules":[{"toolName":request.tool_name,"ruleContent":content}],
        "behavior":"allow", "destination":"localSettings"
    }])
    .to_string();
    persist_permission_updates_for_context(workspace, overrides, &updates)
}

fn persist_permission_updates_for_context(
    workspace: &std::path::Path,
    overrides: &poem_config::ConfigOverrides,
    updates: &str,
) -> Result<bool, GuiError> {
    let mut config = crate::commands::config::AppConfig {
        working_directory: workspace.display().to_string(),
        ..Default::default()
    };
    persist_permission_updates_json_with_overrides(&mut config, updates, overrides)
}

fn validate_edited_shell_rule(
    request: &PermissionRequest,
    response: &PermissionResponse,
) -> Result<(), GuiError> {
    let Some(rule) = response.edited_rule.as_deref() else {
        return Ok(());
    };
    if response.decision != "always_allow" {
        return Err(permission_error(
            "gui.permission.rule_validation_failed",
            "gui.permission.invalidResponse",
            t_with_params("gui.onlyAlwaysAllowCanSubmitEditedRule", &[]),
        ));
    }
    if !matches!(
        request.tool_name.trim().to_ascii_lowercase().as_str(),
        "bash" | "powershell"
    ) {
        return Err(permission_error(
            "gui.permission.rule_validation_failed",
            "gui.permission.invalidResponse",
            t_with_params("gui.editedRuleOnlyAllowedForBashOrPowershell", &[]),
        ));
    }
    let trimmed = rule.trim();
    if trimmed.is_empty() || matches!(trimmed, "*" | "**") {
        return Err(permission_error(
            "gui.permission.rule_validation_failed",
            "gui.permission.invalidResponse",
            t_with_params("gui.editedRuleCannotBeEmptyOrWildcard", &[]),
        ));
    }
    if trimmed.len() > 4096 || trimmed.chars().any(char::is_control) {
        return Err(permission_error(
            "gui.permission.rule_validation_failed",
            "gui.permission.invalidResponse",
            t_with_params("gui.editedRuleContainsIllegalControlCharsOrTooLong", &[]),
        ));
    }
    Ok(())
}

fn persist_permission_updates_json_with_overrides(
    config: &mut crate::commands::config::AppConfig,
    permission_updates_json: &str,
    overrides: &poem_config::ConfigOverrides,
) -> Result<bool, GuiError> {
    let updates =
        poem_cli::permission_updates::parse_permission_updates_json(permission_updates_json)
            .map_err(|error| {
                permission_error(
                    "gui.permission.rule_validation_failed",
                    "gui.permission.invalidResponse",
                    error,
                )
            })?;
    if updates.is_empty() {
        return Ok(false);
    }

    let working_directory = std::path::Path::new(&config.working_directory);
    let mut resolved = poem_config::load_runtime_config(
        working_directory,
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        overrides.clone(),
    )
    .map_err(|error| {
        permission_error(
            "gui.permission.persistence_failed",
            "gui.permission.resolveFailed",
            t_with_params(
                "gui.loadPermissionRuntimeConfigFailed",
                &[("error", &error.to_string())],
            ),
        )
    })?;
    let mut pre_plan_permission_mode = None;
    let report = poem_cli::permission_updates::apply_permission_updates_to_resolved(
        &mut resolved,
        &mut pre_plan_permission_mode,
        &updates,
    )
    .map_err(|error| {
        permission_error(
            "gui.permission.persistence_failed",
            "gui.permission.resolveFailed",
            error,
        )
    })?;
    poem_config::clear_global_cache();
    config.permission_rules.clear();
    crate::commands::permissions_config::apply_standard_permissions(
        &mut config.permission_rules,
        &resolved.project.permissions,
    );
    println!(
        "[permissions] applied suggested permission updates applied={} persisted={}",
        report.applied_updates, report.persisted_updates
    );
    Ok(report.persisted_updates > 0)
}

fn permission_risk_level(tool_name: &str, reason: &str) -> String {
    let text = format!(
        "{} {}",
        tool_name.to_ascii_lowercase(),
        reason.to_ascii_lowercase()
    );
    if text.contains("delete")
        || text.contains("remove")
        || text.contains("write")
        || text.contains("outside")
        || text.contains("sudo")
        || text.contains("rm ")
        || text.contains("删除")
        || text.contains("写入")
    {
        "high".to_string()
    } else if text.contains("read") || text.contains("读取") || text.contains("list") {
        "low".to_string()
    } else {
        "medium".to_string()
    }
}

fn permission_update_destinations(source: Option<&str>) -> Vec<String> {
    let Some(source) = source else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(source) else {
        return Vec::new();
    };
    let Some(updates) = value.as_array() else {
        return Vec::new();
    };
    let mut destinations = Vec::new();
    for destination in updates.iter().filter_map(|update| {
        update
            .get("destination")
            .and_then(serde_json::Value::as_str)
    }) {
        if !destinations.iter().any(|existing| existing == destination) {
            destinations.push(destination.to_string());
        }
    }
    destinations
}

fn supported_permission_decisions(
    tool_name: &str,
    updates_json: Option<&str>,
    parameters: &serde_json::Value,
) -> Vec<String> {
    let normalized = tool_name.trim().to_ascii_lowercase();
    let mut decisions = vec!["allow".to_string()];
    if is_computer_use_tool(tool_name) {
        // 桌面操作在会话内只确认一次：之后同一会话的 Computer Use 工具调用不再弹窗。
        decisions.push("allow_session".to_string());
        decisions.push("deny".to_string());
        return decisions;
    }
    if updates_json.is_some() {
        if normalized == "read" || is_file_edit_tool(&normalized) {
            decisions.push(file_session_decision(parameters));
        } else {
            decisions.push("apply_suggestions".to_string());
        }
    } else if is_file_edit_tool(&normalized) {
        decisions.push(file_session_decision(parameters));
    } else if matches!(normalized.as_str(), "bash" | "powershell") {
        // Offer a session scope for the exact command so repeated identical
        // shell requests are not re-prompted within this conversation.
        if suggested_always_rule(tool_name, updates_json, parameters).is_some() {
            decisions.push("allow_session".to_string());
            decisions.push("always_allow".to_string());
        }
    } else if normalized != "read" {
        decisions.push("always_allow".to_string());
    }
    // “始终允许”对有会话的请求是会话级的（不写任何规则），所以任何请求都可以提供，
    // 包括没有建议规则的 Read / Shell；是否真的有会话由 `with_session_always_allow` 决定。
    decisions.push("deny".to_string());
    decisions
}

/// 有会话的请求补上会话级“始终允许”（去重）；没有会话的（如 MCP 授权）保持原样。
fn with_session_always_allow(mut decisions: Vec<String>, has_session: bool) -> Vec<String> {
    if has_session && !decisions.iter().any(|item| item == "always_allow") {
        let deny = decisions
            .iter()
            .position(|item| item == "deny")
            .unwrap_or(decisions.len());
        decisions.insert(deny, "always_allow".to_string());
    }
    decisions
}

fn is_file_edit_tool(normalized_tool_name: &str) -> bool {
    matches!(normalized_tool_name, "write" | "edit" | "notebookedit")
}

fn file_session_decision(parameters: &serde_json::Value) -> String {
    let Some(path) = parameters
        .get("file_path")
        .or_else(|| parameters.get("notebook_path"))
        .and_then(serde_json::Value::as_str)
    else {
        return "allow_session".to_string();
    };
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    let global_poem = poem_config::default_user_home_dir()
        .map(|home| {
            home.join(".poem")
                .to_string_lossy()
                .replace('\\', "/")
                .to_ascii_lowercase()
        })
        .is_some_and(|root| normalized == root || normalized.starts_with(&(root + "/")));
    if global_poem {
        "allow_global_poem_session".to_string()
    } else if normalized.contains("/.poem/") || normalized.ends_with("/.poem") {
        "allow_poem_session".to_string()
    } else {
        "allow_session".to_string()
    }
}

fn suggested_always_rule(
    tool_name: &str,
    updates_json: Option<&str>,
    parameters: &serde_json::Value,
) -> Option<String> {
    if updates_json.is_some()
        || !matches!(
            tool_name.trim().to_ascii_lowercase().as_str(),
            "bash" | "powershell"
        )
    {
        return None;
    }
    parameters
        .get("command")
        .or_else(|| parameters.get("cmd"))
        .or_else(|| parameters.get("shell_command"))
        .or_else(|| parameters.get("script"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|command| !command.is_empty() && command.len() <= 4096)
        .map(ToString::to_string)
}

fn build_permission_diagnostics(
    working_directory: &std::path::Path,
    tool_name: &str,
    parameters: &serde_json::Value,
    updates_json: Option<&str>,
    session_rules: Vec<poem_permission::PermissionRuleValue>,
) -> PermissionDiagnostics {
    let Ok(resolved) = poem_config::load_runtime_config(
        working_directory,
        None,
        poem_gui_core::query::cli_env_config_from_process(),
        poem_config::ConfigOverrides::default(),
    ) else {
        return PermissionDiagnostics::default();
    };
    let mut records = Vec::new();
    let mut source_paths = std::collections::HashMap::new();
    for source in &resolved.settings_sources {
        let permission_source = match source.source {
            poem_config::ResolvedSettingSourceKind::UserSettings => {
                poem_permission::PermissionRuleSource::UserSettings
            }
            poem_config::ResolvedSettingSourceKind::ProjectSettings => {
                poem_permission::PermissionRuleSource::ProjectSettings
            }
            poem_config::ResolvedSettingSourceKind::LocalSettings => {
                poem_permission::PermissionRuleSource::LocalSettings
            }
            poem_config::ResolvedSettingSourceKind::FlagSettings => {
                poem_permission::PermissionRuleSource::FlagSettings
            }
            poem_config::ResolvedSettingSourceKind::PolicySettings => {
                poem_permission::PermissionRuleSource::PolicySettings
            }
        };
        source_paths.insert(
            permission_source,
            source
                .path
                .as_ref()
                .map(|path| path.to_string_lossy().to_string()),
        );
        append_permission_records(
            &mut records,
            permission_source,
            poem_permission::PermissionBehavior::Allow,
            &source.config.permissions.allow,
        );
        append_permission_records(
            &mut records,
            permission_source,
            poem_permission::PermissionBehavior::Deny,
            &source.config.permissions.deny,
        );
        append_permission_records(
            &mut records,
            permission_source,
            poem_permission::PermissionBehavior::Ask,
            &source.config.permissions.ask,
        );
    }
    if resolved.settings_sources.is_empty() {
        append_permission_records(
            &mut records,
            poem_permission::PermissionRuleSource::ProjectSettings,
            poem_permission::PermissionBehavior::Allow,
            &resolved.project.permissions.allow,
        );
        append_permission_records(
            &mut records,
            poem_permission::PermissionRuleSource::ProjectSettings,
            poem_permission::PermissionBehavior::Deny,
            &resolved.project.permissions.deny,
        );
        append_permission_records(
            &mut records,
            poem_permission::PermissionRuleSource::ProjectSettings,
            poem_permission::PermissionBehavior::Ask,
            &resolved.project.permissions.ask,
        );
    }
    for rule in session_rules {
        records.push(poem_permission::PermissionRuleRecord {
            source: poem_permission::PermissionRuleSource::Session,
            behavior: poem_permission::PermissionBehavior::Allow,
            rule_value: rule,
        });
    }

    let managed_rules_only = resolved.settings_sources.iter().any(|source| {
        source.source == poem_config::ResolvedSettingSourceKind::PolicySettings
            && source.config.allow_managed_permission_rules_only == Some(true)
    });
    let active_records = records
        .iter()
        .filter(|record| is_active_permission_record(record, managed_rules_only))
        .cloned()
        .collect::<Vec<_>>();

    let mut context = poem_permission::ToolPermissionContext {
        mode: poem_permission::PermissionMode::parse(&resolved.permission_mode),
        ..poem_permission::ToolPermissionContext::default()
    };
    context = poem_permission::apply_permission_rules_to_context(&context, &active_records);
    let updates = updates_json
        .and_then(|source| poem_cli::permission_updates::parse_permission_updates_json(source).ok())
        .unwrap_or_default();
    let updated_context = if managed_rules_only {
        context.clone()
    } else {
        poem_permission::apply_permission_updates(&context, &updates)
    };
    let existing_rules = records
        .iter()
        .filter(|record| {
            record.rule_value.tool_name == "*"
                || record.rule_value.tool_name.eq_ignore_ascii_case(tool_name)
        })
        .map(|record| PermissionRuleDiagnostic {
            rule: poem_permission::permission_rule_value_to_string(&record.rule_value),
            behavior: record.behavior.as_str().to_string(),
            source: record.source.as_str().to_string(),
            source_path: source_paths.get(&record.source).cloned().flatten(),
            matches_request: permission_rule_matches_request(
                &record.rule_value,
                tool_name,
                parameters,
            ),
            active: is_active_permission_record(record, managed_rules_only),
        })
        .collect();
    let shadowed_rules = poem_permission::detect_unreachable_rules(
        &updated_context,
        poem_permission::DetectUnreachableRulesOptions {
            sandbox_auto_allow_enabled: resolved
                .project
                .sandbox
                .as_ref()
                .and_then(|sandbox| sandbox.get("enabled"))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        },
    )
    .into_iter()
    .filter(|shadowed| {
        shadowed.rule.rule_value.tool_name == "*"
            || shadowed
                .rule
                .rule_value
                .tool_name
                .eq_ignore_ascii_case(tool_name)
    })
    .map(|shadowed| PermissionShadowDiagnostic {
        rule: poem_permission::permission_rule_value_to_string(&shadowed.rule.rule_value),
        reason: shadowed.reason,
        shadowed_by: poem_permission::permission_rule_value_to_string(
            &shadowed.shadowed_by.rule_value,
        ),
        shadowed_by_source: shadowed.shadowed_by.source.as_str().to_string(),
        fix: shadowed.fix,
    })
    .collect();
    PermissionDiagnostics {
        update_diff: updates
            .iter()
            .map(|update| permission_update_diagnostic(update, !managed_rules_only))
            .collect(),
        existing_rules,
        shadowed_rules,
        managed_rules_only,
    }
}

fn is_active_permission_record(
    record: &poem_permission::PermissionRuleRecord,
    managed_rules_only: bool,
) -> bool {
    !managed_rules_only || record.source == poem_permission::PermissionRuleSource::PolicySettings
}

fn append_permission_records(
    records: &mut Vec<poem_permission::PermissionRuleRecord>,
    source: poem_permission::PermissionRuleSource,
    behavior: poem_permission::PermissionBehavior,
    rules: &[String],
) {
    records.extend(
        rules
            .iter()
            .map(|rule| poem_permission::PermissionRuleRecord {
                source,
                behavior,
                rule_value: poem_permission::permission_rule_value_from_string(rule),
            }),
    );
}

fn permission_update_diagnostic(
    update: &poem_permission::PermissionUpdate,
    effective: bool,
) -> PermissionUpdateDiagnostic {
    use poem_permission::PermissionUpdate;
    match update {
        PermissionUpdate::AddRules {
            rules,
            behavior,
            destination,
        }
        | PermissionUpdate::ReplaceRules {
            rules,
            behavior,
            destination,
        }
        | PermissionUpdate::RemoveRules {
            rules,
            behavior,
            destination,
        } => PermissionUpdateDiagnostic {
            operation: match update {
                PermissionUpdate::AddRules { .. } => "addRules",
                PermissionUpdate::ReplaceRules { .. } => "replaceRules",
                _ => "removeRules",
            }
            .to_string(),
            behavior: Some(behavior.as_str().to_string()),
            destination: destination.as_str().to_string(),
            rules: rules
                .iter()
                .map(poem_permission::permission_rule_value_to_string)
                .collect(),
            directories: Vec::new(),
            mode: None,
            persistent: poem_permission::supports_persistence(*destination),
            effective,
        },
        PermissionUpdate::SetMode { mode, destination } => PermissionUpdateDiagnostic {
            operation: "setMode".to_string(),
            behavior: None,
            destination: destination.as_str().to_string(),
            rules: Vec::new(),
            directories: Vec::new(),
            mode: Some(mode.name().to_string()),
            persistent: poem_permission::supports_persistence(*destination),
            effective,
        },
        PermissionUpdate::AddDirectories {
            directories,
            destination,
        }
        | PermissionUpdate::RemoveDirectories {
            directories,
            destination,
        } => PermissionUpdateDiagnostic {
            operation: if matches!(update, PermissionUpdate::AddDirectories { .. }) {
                "addDirectories"
            } else {
                "removeDirectories"
            }
            .to_string(),
            behavior: None,
            destination: destination.as_str().to_string(),
            rules: Vec::new(),
            directories: directories.clone(),
            mode: None,
            persistent: poem_permission::supports_persistence(*destination),
            effective,
        },
    }
}

fn permission_rule_matches_request(
    rule: &poem_permission::PermissionRuleValue,
    tool_name: &str,
    parameters: &serde_json::Value,
) -> bool {
    let input_json = serde_json::to_string(parameters).ok();
    poem_permission::permission_rule_value_matches(rule, tool_name, input_json.as_deref())
}

#[cfg(test)]
fn same_terminal_command_request(a: &PermissionRequest, b: &PermissionRequest) -> bool {
    if a.tool_name != b.tool_name {
        return false;
    }
    if let (Some(a_domain), Some(b_domain)) = (
        webfetch_domain_permission_pattern(a),
        webfetch_domain_permission_pattern(b),
    ) {
        return a_domain == b_domain;
    }
    let Some(a_command) = permission_request_command(a) else {
        return false;
    };
    let Some(b_command) = permission_request_command(b) else {
        return false;
    };
    if a.tool_name.eq_ignore_ascii_case("Bash") {
        a_command == b_command
    } else {
        a_command.eq_ignore_ascii_case(b_command)
    }
}

fn permission_request_command(request: &PermissionRequest) -> Option<&str> {
    request
        .parameters
        .get("command")
        .or_else(|| request.parameters.get("cmd"))
        .or_else(|| request.parameters.get("shell_command"))
        .or_else(|| request.parameters.get("script"))
        .and_then(|value| value.as_str())
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

fn webfetch_domain_permission_pattern(request: &PermissionRequest) -> Option<String> {
    if !request.tool_name.eq_ignore_ascii_case("WebFetch") {
        return None;
    }
    request
        .parameters
        .get("host")
        .and_then(|value| value.as_str())
        .map(poem_cli::sandbox_permissions::normalize_sandbox_host)
        .filter(|host| !host.is_empty())
        .map(|host| format!("domain:{host}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computer_use_prompts_once_per_session_and_stays_session_scoped() {
        let tool = format!("{COMPUTER_USE_TOOL_PREFIX}left_click");
        assert_eq!(
            supported_permission_decisions(&tool, None, &serde_json::json!({})),
            vec!["allow", "allow_session", "deny"]
        );
        assert!(!computer_use_session_allowed(Some("cu-s1"), &tool));
        COMPUTER_USE_SESSION_ALLOW
            .lock()
            .insert("cu-s1".to_string());
        assert!(computer_use_session_allowed(Some("cu-s1"), &tool));
        assert!(
            !computer_use_session_allowed(Some("cu-s2"), &tool),
            "other sessions still ask"
        );
        assert!(!computer_use_session_allowed(None, &tool));
        assert!(
            !computer_use_session_allowed(Some("cu-s1"), "mcp__other__tool"),
            "only computer-use tools"
        );
    }

    #[test]
    fn session_always_allow_is_offered_to_every_session_request_but_not_global_ones() {
        let read = supported_permission_decisions("Read", None, &serde_json::json!({}));
        assert_eq!(read, vec!["allow", "deny"]);
        // 有会话：Read 也能会话级“始终允许”，且排在 deny 之前、不重复。
        assert_eq!(
            with_session_always_allow(read.clone(), true),
            vec!["allow", "always_allow", "deny"]
        );
        let bash = supported_permission_decisions(
            "Bash",
            None,
            &serde_json::json!({"command":"cargo test"}),
        );
        let with = with_session_always_allow(bash.clone(), true);
        assert_eq!(
            with.iter().filter(|item| *item == "always_allow").count(),
            1
        );
        // 没有会话（如 MCP 授权）：保持原样。
        assert_eq!(
            with_session_always_allow(read, false),
            vec!["allow", "deny"]
        );
    }

    #[test]
    fn session_override_allows_only_that_session_and_keeps_deny_rules() {
        crate::commands::config::tests::with_isolated_config_home(|home, _workspace| {
            std::fs::create_dir_all(home).unwrap();
            let root =
                std::env::temp_dir().join(format!("session-override-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(root.join(".poem")).unwrap();
            std::fs::write(
                root.join(".poem/settings.json"),
                r#"{"permissions":{"allow":[],"ask":[],"deny":["Write"]}}"#,
            )
            .unwrap();
            poem_config::clear_global_cache();
            let overrides = poem_config::ConfigOverrides::default();
            let input = serde_json::json!({"command":"echo hi"});
            let decide = |session: Option<&str>, tool: &str| {
                configured_permission_response_for_session(session, &root, tool, &input, &overrides)
                    .unwrap()
                    .map(|response| response.decision)
            };
            let (mine, other) = ("override-session-a", "override-session-b");
            // 没有覆盖：全局默认仍需询问（没有预设 => 没有结论）。
            assert_eq!(decide(Some(mine), "PendingAuditTool"), None);
            poem_gui_core::runtime::set_session_permission_override(
                mine,
                Some(poem_gui_core::runtime::SessionPermissionOverride {
                    level: "full_access".into(),
                    preset_id: "full_access".into(),
                }),
            );
            // 覆盖只对该会话生效，且不落盘。
            assert_eq!(
                decide(Some(mine), "PendingAuditTool").as_deref(),
                Some("allow")
            );
            assert_eq!(decide(Some(other), "PendingAuditTool"), None);
            assert_eq!(decide(None, "PendingAuditTool"), None);
            // 显式拒绝规则仍然优先。
            assert_eq!(decide(Some(mine), "Write").as_deref(), Some("deny"));
            // 清除覆盖后回落到全局默认。
            poem_gui_core::runtime::set_session_permission_override(mine, None);
            assert_eq!(decide(Some(mine), "PendingAuditTool"), None);
        });
    }

    #[test]
    fn waiting_request_is_released_after_switching_to_full_access() {
        // 权限档位是仅用户级字段：切到 full_access 要写在（隔离的）用户级设置里，工作区文件放宽无效。
        crate::commands::config::tests::with_isolated_config_home(|home, _workspace| {
            std::fs::create_dir_all(home).unwrap();
            waiting_request_is_released_after_switching_to_full_access_in(
                &home.join("settings.json"),
            );
        });
    }

    fn waiting_request_is_released_after_switching_to_full_access_in(
        user_settings: &std::path::Path,
    ) {
        let root = std::env::temp_dir().join(format!("pending-recheck-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join(".poem")).unwrap();
        let settings = root.join(".poem/settings.json");
        std::fs::write(
            &settings,
            r#"{"permissionMode":"ask","permissions":{"allow":[],"deny":[],"ask":[]}}"#,
        )
        .unwrap();
        let id = format!("pending-recheck-{}", uuid::Uuid::new_v4());
        let (tx, rx) = std::sync::mpsc::channel();
        PENDING_PERMISSIONS.lock().push(PendingPermission {
            request: request(&id, "PendingAuditTool", "audit"),
            session_id: Some("audit".into()),
            working_directory: root.clone(),
            config_overrides: poem_config::ConfigOverrides::default(),
            response_tx: PermissionResponseSender::Std(tx),
        });
        let input = serde_json::json!({"command":"audit"});
        assert!(
            reevaluate_pending_permission(
                &id,
                None,
                &root,
                "PendingAuditTool",
                &input,
                &poem_config::ConfigOverrides::default()
            )
            .is_none()
        );
        std::fs::write(user_settings, r#"{"permissionMode":"ask","sandbox":{"permissionPreset":"full_access"},"permissions":{"allow":[],"deny":[],"ask":[]}}"#).unwrap();
        poem_config::clear_global_cache();
        let response = reevaluate_pending_permission(
            &id,
            None,
            &root,
            "PendingAuditTool",
            &input,
            &poem_config::ConfigOverrides::default(),
        )
        .unwrap();
        assert_eq!(response.decision, "allow");
        assert!(pending_permission_request(&id).is_none());
        assert!(matches!(
            rx.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Disconnected)
        ));
        assert!(
            reevaluate_pending_permission(
                &id,
                None,
                &root,
                "PendingAuditTool",
                &input,
                &poem_config::ConfigOverrides::default()
            )
            .is_none()
        );
        let overrides = poem_config::ConfigOverrides {
            permission_mode: Some("dontAsk".into()),
            ..Default::default()
        };
        let response = configured_permission_response_with_overrides(
            &root,
            "PendingAuditTool",
            &input,
            &overrides,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            response.decision, "deny",
            "the query override must survive the second enforcement boundary"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn configured_permissions_recheck_presets_and_dont_ask_without_interaction() {
        // 档位与 permissionMode 的放宽只在用户级设置里生效；工作区文件只负责 deny 规则。
        crate::commands::config::tests::with_isolated_config_home(|home, _workspace| {
            std::fs::create_dir_all(home).unwrap();
            configured_permissions_recheck_in(&home.join("settings.json"));
        });
    }

    fn configured_permissions_recheck_in(user_settings: &std::path::Path) {
        let root =
            std::env::temp_dir().join(format!("permission-recheck-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join(".poem")).unwrap();
        let settings = user_settings.to_path_buf();
        for (mode, preset, deny, expected) in [
            ("ask", "full_access", false, "allow"),
            ("ask", "full_access", true, "deny"),
            ("dontAsk", "full_access", false, "deny"),
            ("ask", "risk_only", false, "allow"),
        ] {
            std::fs::write(
                &settings,
                serde_json::json!({
                    "permissionMode":mode, "sandbox":{"permissionPreset":preset},
                    "permissions":{"allow":[],"ask":[],"deny":if deny {vec!["Write"]} else {vec![]}}
                })
                .to_string(),
            )
            .unwrap();
            poem_config::clear_global_cache();
            let response = configured_permission_response(&root, "Write", &serde_json::json!({}))
                .unwrap()
                .unwrap();
            assert_eq!(
                response.decision, expected,
                "mode={mode}, preset={preset}, deny={deny}"
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    fn request(id: &str, tool_name: &str, command: &str) -> PermissionRequest {
        PermissionRequest {
            id: id.to_string(),
            tool_name: tool_name.to_string(),
            parameters: serde_json::json!({ "command": command }),
            reason: "test".to_string(),
            request_id: id.to_string(),
            worker_name: None,
            permission_updates_json: None,
            risk_level: "medium".to_string(),
            supported_decisions: vec!["allow".to_string(), "deny".to_string()],
            permission_update_destinations: Vec::new(),
            suggested_always_rule: Some(command.to_string()),
            diagnostics: PermissionDiagnostics::default(),
        }
    }

    fn push_pending(id: &str, session_id: Option<&str>) {
        let (tx, _rx) = std::sync::mpsc::channel();
        PENDING_PERMISSIONS.lock().push(PendingPermission {
            request: request(id, "tool", "cmd"),
            session_id: session_id.map(str::to_string),
            working_directory: std::env::temp_dir(),
            config_overrides: poem_config::ConfigOverrides::default(),
            response_tx: PermissionResponseSender::Std(tx),
        });
    }

    fn is_pending(id: &str) -> bool {
        PENDING_PERMISSIONS
            .lock()
            .iter()
            .any(|pending| pending.request.request_id == id)
    }

    #[test]
    fn query_timeout_pauses_for_own_session_and_global_mcp_consent_only() {
        let tag = uuid::Uuid::new_v4().to_string();
        let mine = format!("session-mine-{tag}");
        let other = format!("session-other-{tag}");
        let consent_id = format!("{MCP_CONSENT_REQUEST_PREFIX}docs:{tag}");
        let plain_global = format!("plain-global-{tag}");

        // 别的会话的普通请求不应让本会话暂停计时。
        push_pending(&format!("req-other-{tag}"), Some(&other));
        assert!(!has_pending_permission_for_session(&mine));

        // 无会话但不是 MCP 授权的请求同样不算。
        push_pending(&plain_global, None);
        assert!(!has_pending_permission_for_session(&mine));

        // 本会话自己的请求算。
        push_pending(&format!("req-mine-{tag}"), Some(&mine));
        assert!(has_pending_permission_for_session(&mine));
        cancel_pending_permissions_for_session(&mine);
        assert!(!has_pending_permission_for_session(&mine));
        assert!(!is_pending(&format!("req-mine-{tag}")));

        // 全局 MCP 授权请求：任何会话都算，终止时一并撤销。
        push_pending(&consent_id, None);
        assert!(has_pending_permission_for_session(&mine));
        cancel_pending_permissions_for_session(&mine);
        assert!(!is_pending(&consent_id));

        // 撤销不能误伤别的会话和普通无会话请求。
        assert!(is_pending(&format!("req-other-{tag}")));
        assert!(is_pending(&plain_global));
        cancel_pending_permissions_for_session(&other);
        remove_pending_permission_request(&plain_global);
    }

    fn webfetch_request(id: &str, host: &str) -> PermissionRequest {
        PermissionRequest {
            id: id.to_string(),
            tool_name: "WebFetch".to_string(),
            parameters: serde_json::json!({ "host": host }),
            reason: "test".to_string(),
            request_id: id.to_string(),
            worker_name: None,
            permission_updates_json: None,
            risk_level: "low".to_string(),
            supported_decisions: vec![
                "allow".to_string(),
                "always_allow".to_string(),
                "deny".to_string(),
            ],
            permission_update_destinations: Vec::new(),
            suggested_always_rule: None,
            diagnostics: PermissionDiagnostics::default(),
        }
    }

    #[test]
    fn different_terminal_commands_do_not_batch_resolve() {
        let first = request("one", "PowerShell", "Get-ChildItem -Force");
        let second = request("two", "PowerShell", "Get-Process poem");

        assert!(!same_terminal_command_request(&first, &second));
    }

    #[test]
    fn same_terminal_command_batches_case_insensitively() {
        let first = request("one", "PowerShell", "Get-ChildItem -Force");
        let second = request("two", "PowerShell", "get-childitem -force");

        assert!(same_terminal_command_request(&first, &second));
    }

    #[test]
    fn same_command_on_different_terminal_does_not_batch_resolve() {
        let first = request("one", "PowerShell", "dir");
        let second = request("two", "cmd", "dir");

        assert!(!same_terminal_command_request(&first, &second));
    }

    #[test]
    fn webfetch_sandbox_permission_pattern_matches_standard_domain_rule() {
        let request = webfetch_request("one", "Example.COM");

        assert_eq!(
            webfetch_domain_permission_pattern(&request).as_deref(),
            Some("domain:example.com")
        );
    }

    #[test]
    #[ignore = "requires an isolated POEM_CONFIG_DIR"]
    fn explicit_always_allow_persists_when_automatic_persistence_is_disabled() {
        let isolated_root = std::env::var_os("POEM_CONFIG_DIR").expect("isolated config directory");
        let isolated_root = std::path::PathBuf::from(isolated_root);
        assert!(
            isolated_root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("permission-regression-")
        );
        std::fs::create_dir_all(&isolated_root).unwrap();
        let mut config = crate::commands::config::AppConfig::default();
        config.working_directory = isolated_root.to_string_lossy().into_owned();
        config.auto_persist_always_allow_terminal_commands = false;
        crate::commands::config::save_config_internal(&config).unwrap();
        let request = request("manual-always", "Bash", "echo permission-regression");
        assert!(
            !crate::commands::config::try_load_config_internal()
                .unwrap()
                .auto_persist_always_allow_terminal_commands
        );
        assert!(
            persist_always_allow_rule_for_request(
                &request,
                Some("echo permission-regression"),
                &isolated_root,
                &poem_config::ConfigOverrides::default()
            )
            .unwrap()
        );
        let persisted: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(poem_config::loader::editable_local_settings_path(
                &isolated_root,
            ))
            .unwrap(),
        )
        .unwrap();
        let allows = persisted["permissions"]["allow"]
            .as_array()
            .expect("persistent allow rules");
        assert!(
            allows
                .iter()
                .any(|rule| rule.as_str() == Some("Bash(echo permission-regression)")),
            "{persisted}"
        );
    }

    #[test]
    fn pending_permission_snapshot_disappears_after_resolution() {
        let request_id = format!("permission-snapshot-{}", uuid::Uuid::new_v4());
        let (response_tx, response_rx) = oneshot::channel();
        PENDING_PERMISSIONS.lock().push(PendingPermission {
            request: PermissionRequest {
                id: uuid::Uuid::new_v4().to_string(),
                tool_name: "Write".to_string(),
                parameters: serde_json::json!({
                    "file_path": "src/lib.rs",
                    "content": "pub fn value() -> u8 { 1 }\n"
                }),
                reason: "test".to_string(),
                request_id: request_id.clone(),
                worker_name: None,
                permission_updates_json: None,
                risk_level: "high".to_string(),
                supported_decisions: vec![
                    "allow".to_string(),
                    "allow_session".to_string(),
                    "deny".to_string(),
                ],
                permission_update_destinations: Vec::new(),
                suggested_always_rule: None,
                diagnostics: PermissionDiagnostics::default(),
            },
            session_id: Some("session-test".to_string()),
            working_directory: std::env::temp_dir(),
            config_overrides: poem_config::ConfigOverrides::default(),
            response_tx: PermissionResponseSender::Tokio(response_tx),
        });

        let snapshot = pending_permission_request(&request_id).expect("pending snapshot");
        assert_eq!(snapshot.request.tool_name, "Write");
        assert_eq!(snapshot.session_id.as_deref(), Some("session-test"));
        assert_eq!(
            snapshot.request.parameters["file_path"],
            serde_json::Value::String("src/lib.rs".to_string())
        );

        assert_eq!(
            handle_permission_response(
                request_id.clone(),
                PermissionResponse {
                    decision: "deny".to_string(),
                    feedback: Some("use another path".to_string()),
                    edited_rule: None,
                },
            )
            .unwrap(),
            vec![request_id.clone()]
        );
        let response = response_rx.blocking_recv().expect("permission response");
        assert_eq!(response.decision, "deny");
        assert_eq!(response.feedback.as_deref(), Some("use another path"));
        assert!(pending_permission_request(&request_id).is_none());
    }

    #[test]
    fn same_webfetch_domain_batches_case_insensitively() {
        let first = webfetch_request("one", "Example.COM");
        let second = webfetch_request("two", "example.com");

        assert!(same_terminal_command_request(&first, &second));
    }

    #[test]
    fn different_webfetch_domains_do_not_batch_resolve() {
        let first = webfetch_request("one", "example.com");
        let second = webfetch_request("two", "other.example.com");

        assert!(!same_terminal_command_request(&first, &second));
    }

    #[test]
    fn gui_supported_decisions_follow_tui_tool_scopes() {
        let read_updates = serde_json::json!([{
            "type": "addRules",
            "rules": [{"toolName": "Read", "ruleContent": "/workspace/**"}],
            "behavior": "allow",
            "destination": "session"
        }])
        .to_string();
        assert_eq!(
            supported_permission_decisions(
                "Read",
                Some(&read_updates),
                &serde_json::json!({"file_path":"D:/workspace/src/lib.rs"}),
            ),
            vec!["allow", "allow_session", "deny"]
        );
        assert_eq!(
            supported_permission_decisions(
                "Bash",
                Some(&read_updates),
                &serde_json::json!({"command":"cargo test"}),
            ),
            vec!["allow", "apply_suggestions", "deny"]
        );
        assert_eq!(
            supported_permission_decisions(
                "Bash",
                None,
                &serde_json::json!({"command":"cargo test"}),
            ),
            vec!["allow", "allow_session", "always_allow", "deny"]
        );
        assert_eq!(
            supported_permission_decisions("McpCall", None, &serde_json::json!({})),
            vec!["allow", "always_allow", "deny"]
        );
    }

    #[test]
    fn gui_permission_metadata_exposes_risk_and_rule_destinations() {
        let updates = serde_json::json!([
            {"type":"addRules","rules":[],"behavior":"allow","destination":"session"},
            {"type":"addRules","rules":[],"behavior":"allow","destination":"userSettings"},
            {"type":"addRules","rules":[],"behavior":"allow","destination":"session"}
        ])
        .to_string();
        assert_eq!(
            permission_risk_level("Write", "write outside workspace"),
            "high"
        );
        assert_eq!(permission_risk_level("Read", "read file"), "low");
        assert_eq!(permission_risk_level("McpCall", "invoke server"), "medium");
        assert_eq!(
            permission_update_destinations(Some(&updates)),
            vec!["session", "userSettings"]
        );
    }

    #[test]
    fn gui_permission_response_rejects_unsupported_scope_and_unknown_request() {
        let request_id = format!("permission-scope-{}", uuid::Uuid::new_v4());
        let (response_tx, _response_rx) = oneshot::channel();
        PENDING_PERMISSIONS.lock().push(PendingPermission {
            request: PermissionRequest {
                id: uuid::Uuid::new_v4().to_string(),
                tool_name: "Bash".to_string(),
                parameters: serde_json::json!({"command":"cargo test"}),
                reason: "test".to_string(),
                request_id: request_id.clone(),
                worker_name: None,
                permission_updates_json: None,
                risk_level: "medium".to_string(),
                supported_decisions: vec!["allow".to_string(), "deny".to_string()],
                permission_update_destinations: Vec::new(),
                suggested_always_rule: Some("cargo test".to_string()),
                diagnostics: PermissionDiagnostics::default(),
            },
            session_id: Some("session-test".to_string()),
            working_directory: std::env::temp_dir(),
            config_overrides: poem_config::ConfigOverrides::default(),
            response_tx: PermissionResponseSender::Tokio(response_tx),
        });

        assert!(
            validate_permission_response(
                &request_id,
                &PermissionResponse {
                    decision: "allow".to_string(),
                    feedback: None,
                    edited_rule: None,
                },
            )
            .is_ok()
        );
        assert!(
            validate_permission_response(
                &request_id,
                &PermissionResponse {
                    decision: "always_allow".to_string(),
                    feedback: None,
                    edited_rule: Some("cargo:*".to_string()),
                },
            )
            .is_err()
        );
        assert!(
            validate_permission_response(
                "missing-request",
                &PermissionResponse {
                    decision: "deny".to_string(),
                    feedback: None,
                    edited_rule: None,
                },
            )
            .is_err()
        );
        remove_pending_permission_request(&request_id);
    }

    #[test]
    fn gui_shell_edited_rule_validation_rejects_broad_or_wrong_tool_rules() {
        let bash_request = request("bash-rule", "Bash", "cargo test");
        let valid = PermissionResponse {
            decision: "always_allow".to_string(),
            feedback: None,
            edited_rule: Some("cargo test".to_string()),
        };
        assert!(validate_edited_shell_rule(&bash_request, &valid).is_ok());

        let broad = PermissionResponse {
            edited_rule: Some("*".to_string()),
            ..valid.clone()
        };
        assert!(validate_edited_shell_rule(&bash_request, &broad).is_err());

        let write_request = PermissionRequest {
            tool_name: "Write".to_string(),
            ..bash_request
        };
        assert!(validate_edited_shell_rule(&write_request, &valid).is_err());
    }

    #[test]
    fn gui_file_scope_detects_project_and_global_poem_roots() {
        // 读取用户主目录；隔离配置目录的测试会临时改写 USERPROFILE/HOME，持锁避免并发读到临时值。
        let _lock = crate::commands::config::tests::CONFIG_ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert_eq!(
            file_session_decision(&serde_json::json!({
                "file_path": "D:/workspace/.poem/agents/reviewer.md"
            })),
            "allow_poem_session"
        );
        if let Some(home) = poem_config::default_user_home_dir() {
            assert_eq!(
                file_session_decision(&serde_json::json!({
                    "file_path": home.join(".poem/skills/example.md").to_string_lossy()
                })),
                "allow_global_poem_session"
            );
        }
    }

    #[test]
    fn gui_permission_update_diagnostics_cover_rules_directories_and_mode() {
        let add_rule = poem_permission::PermissionUpdate::AddRules {
            rules: vec![poem_permission::PermissionRuleValue::tool_content(
                "Bash", "cargo:*",
            )],
            behavior: poem_permission::PermissionBehavior::Allow,
            destination: poem_permission::PermissionUpdateDestination::UserSettings,
        };
        let rule = permission_update_diagnostic(&add_rule, true);
        assert_eq!(rule.operation, "addRules");
        assert_eq!(rule.behavior.as_deref(), Some("allow"));
        assert_eq!(rule.destination, "userSettings");
        assert_eq!(rule.rules, vec!["Bash(cargo:*)"]);
        assert!(rule.persistent);
        assert!(rule.effective);

        let directory = permission_update_diagnostic(
            &poem_permission::PermissionUpdate::AddDirectories {
                directories: vec!["D:/workspace/generated".to_string()],
                destination: poem_permission::PermissionUpdateDestination::Session,
            },
            false,
        );
        assert_eq!(directory.operation, "addDirectories");
        assert_eq!(directory.directories, vec!["D:/workspace/generated"]);
        assert!(!directory.persistent);
        assert!(!directory.effective);

        let mode = permission_update_diagnostic(
            &poem_permission::PermissionUpdate::SetMode {
                mode: poem_permission::PermissionMode::AcceptEdits,
                destination: poem_permission::PermissionUpdateDestination::Session,
            },
            true,
        );
        assert_eq!(mode.operation, "setMode");
        assert_eq!(mode.mode.as_deref(), Some("acceptEdits"));
    }

    #[test]
    fn gui_managed_only_diagnostics_only_activate_policy_rules() {
        let user_rule = poem_permission::PermissionRuleRecord {
            source: poem_permission::PermissionRuleSource::UserSettings,
            behavior: poem_permission::PermissionBehavior::Allow,
            rule_value: poem_permission::PermissionRuleValue::tool("Bash"),
        };
        let policy_rule = poem_permission::PermissionRuleRecord {
            source: poem_permission::PermissionRuleSource::PolicySettings,
            behavior: poem_permission::PermissionBehavior::Deny,
            rule_value: poem_permission::PermissionRuleValue::tool("Bash"),
        };

        assert!(!is_active_permission_record(&user_rule, true));
        assert!(is_active_permission_record(&policy_rule, true));
        assert!(is_active_permission_record(&user_rule, false));

        let active_records = [&user_rule, &policy_rule]
            .into_iter()
            .filter(|record| is_active_permission_record(record, true))
            .cloned()
            .collect::<Vec<_>>();
        let context = poem_permission::apply_permission_rules_to_context(
            &poem_permission::ToolPermissionContext::default(),
            &active_records,
        );
        let shadowed = poem_permission::detect_unreachable_rules(
            &context,
            poem_permission::DetectUnreachableRulesOptions {
                sandbox_auto_allow_enabled: false,
            },
        );
        assert!(shadowed.is_empty());
    }

    #[test]
    fn gui_permission_rule_matching_uses_shell_path_and_domain_semantics() {
        assert!(permission_rule_matches_request(
            &poem_permission::PermissionRuleValue::tool("TodoWrite"),
            "todowrite",
            &serde_json::json!({}),
        ));
        assert!(permission_rule_matches_request(
            &poem_permission::PermissionRuleValue::tool_content("Bash", "cargo:*"),
            "Bash",
            &serde_json::json!({"command":"cargo test --workspace"}),
        ));
        assert!(!permission_rule_matches_request(
            &poem_permission::PermissionRuleValue::tool_content("Bash", "cargo:*"),
            "Bash",
            &serde_json::json!({"command":"npm test"}),
        ));
        assert!(permission_rule_matches_request(
            &poem_permission::PermissionRuleValue::tool_content("Read", "D:/workspace/src/**",),
            "Read",
            &serde_json::json!({"file_path":"D:/workspace/src/lib.rs"}),
        ));
        assert!(permission_rule_matches_request(
            &poem_permission::PermissionRuleValue::tool_content("WebFetch", "domain:example.com",),
            "WebFetch",
            &serde_json::json!({"host":"Example.COM"}),
        ));
    }

    #[test]
    fn gui_shadow_diagnostics_report_rule_sources_and_fix() {
        let context = poem_permission::apply_permission_rules_to_context(
            &poem_permission::ToolPermissionContext::default(),
            &[
                poem_permission::PermissionRuleRecord {
                    source: poem_permission::PermissionRuleSource::UserSettings,
                    behavior: poem_permission::PermissionBehavior::Allow,
                    rule_value: poem_permission::PermissionRuleValue::tool_content(
                        "Bash", "cargo:*",
                    ),
                },
                poem_permission::PermissionRuleRecord {
                    source: poem_permission::PermissionRuleSource::PolicySettings,
                    behavior: poem_permission::PermissionBehavior::Deny,
                    rule_value: poem_permission::PermissionRuleValue::tool("Bash"),
                },
            ],
        );
        let shadowed = poem_permission::detect_unreachable_rules(
            &context,
            poem_permission::DetectUnreachableRulesOptions {
                sandbox_auto_allow_enabled: false,
            },
        );
        assert_eq!(shadowed.len(), 1);
        assert_eq!(shadowed[0].rule.source.as_str(), "userSettings");
        assert_eq!(shadowed[0].shadowed_by.source.as_str(), "policySettings");
        assert!(shadowed[0].reason.contains("deny rule"));
        assert!(shadowed[0].fix.contains("policy settings"));
    }
}
