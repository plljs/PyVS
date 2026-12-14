//! PoemAI 交互式权限解析器模块。
//!
//! 实现需要用户交互的工具权限解析，等待用户响应后再返回结果。
//!
//! 文件名称：permission_gate.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_guardian::{ApprovalType, Guardian, GuardianApprovalRequest, GuardianVerdict};
use poem_protocol::{
    PermissionBehavior, PermissionRequest, PermissionResponse, SandboxPermissionRequest,
    SandboxPermissionResponse,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, oneshot};

const DEFAULT_PERMISSION_RESPONSE_TIMEOUT: Duration = Duration::from_secs(120);

/// 用户权限决策枚举。
#[derive(Debug, Clone)]
pub enum PermissionDecision {
    /// 允许工具调用。
    Allow,
    /// 拒绝工具调用。
    Deny {
        /// 拒绝原因（可选）。
        reason: Option<String>,
    },
    /// 允许本次会话（记住）。
    AllowSession,
    /// 永久允许（记住）。
    AllowPermanent,
}

struct PendingRequestGuard(Arc<AtomicUsize>);

impl PendingRequestGuard {
    fn new(counter: Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::SeqCst);
        Self(counter)
    }
}

impl Drop for PendingRequestGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// 权限UI回调类型别名。
pub type PermissionUICallback =
    Arc<dyn Fn(PermissionRequest) -> oneshot::Receiver<PermissionDecision> + Send + Sync>;

/// 沙箱权限UI回调类型别名。
pub type SandboxPermissionUICallback =
    Arc<dyn Fn(SandboxPermissionRequest) -> oneshot::Receiver<bool> + Send + Sync>;

/// 交互式权限解析器结构体。
///
/// 该解析器维护待处理权限请求的队列，并等待UI响应后再返回。
/// 这是生产环境的实现，应该在TUI可用时使用。
pub struct InteractivePermissionResolver {
    /// 当前正在等待 UI 决策的请求数。
    pending_requests: Arc<AtomicUsize>,
    /// UI回调函数（用于显示权限对话框）。
    ui_callback: Option<PermissionUICallback>,
    /// 无UI回调时的默认行为。
    default_behavior: PermissionBehavior,
    /// UI 响应超时。
    response_timeout: Duration,
    session_allowed_tools: Arc<Mutex<std::collections::HashSet<String>>>,
}

impl InteractivePermissionResolver {
    /// 创建新的交互式权限解析器。
    ///
    /// # 参数
    /// - `default_behavior`: 默认权限行为
    ///
    /// # 返回值
    /// 返回InteractivePermissionResolver实例
    pub fn new(default_behavior: PermissionBehavior) -> Self {
        Self {
            pending_requests: Arc::new(AtomicUsize::new(0)),
            ui_callback: None,
            default_behavior,
            response_timeout: DEFAULT_PERMISSION_RESPONSE_TIMEOUT,
            session_allowed_tools: Arc::new(Mutex::new(std::collections::HashSet::new())),
        }
    }

    /// 设置UI回调函数。
    ///
    /// # 参数
    /// - `self`: 解析器对象
    /// - `callback`: UI回调函数
    ///
    /// # 返回值
    /// 返回带有回调的解析器对象
    pub fn with_ui_callback(mut self, callback: PermissionUICallback) -> Self {
        self.ui_callback = Some(callback);
        self
    }

    /// 设置 UI 响应超时。
    pub fn with_response_timeout(mut self, timeout: Duration) -> Self {
        self.response_timeout = timeout;
        self
    }

    /// 请求工具调用权限。
    ///
    /// # 参数
    /// - `self`: 解析器对象
    /// - `request`: 权限请求
    ///
    /// # 返回值
    /// 返回权限响应
    pub async fn resolve(&self, request: PermissionRequest) -> PermissionResponse {
        // 如果没有UI回调，使用默认行为
        let Some(ref callback) = self.ui_callback else {
            return PermissionResponse::new(
                request.tool_use_id.clone(),
                self.default_behavior.clone(),
                Some(permission_message(&self.default_behavior)),
            );
        };

        // Call UI callback and wait for response
        let rx = callback(request.clone());
        let _pending = PendingRequestGuard::new(Arc::clone(&self.pending_requests));

        match tokio::time::timeout(self.response_timeout, rx).await {
            Ok(Ok(decision)) => {
                if matches!(
                    &decision,
                    PermissionDecision::AllowSession | PermissionDecision::AllowPermanent
                ) {
                    self.session_allowed_tools
                        .lock()
                        .await
                        .insert(request.tool_name.clone());
                }
                let (behavior, message) = match decision {
                    PermissionDecision::Allow => (PermissionBehavior::Allow, "Allowed".to_string()),
                    PermissionDecision::Deny { reason } => (
                        PermissionBehavior::Deny,
                        reason.unwrap_or_else(|| "Denied".to_string()),
                    ),
                    PermissionDecision::AllowSession => (
                        PermissionBehavior::Allow,
                        "Allowed for this session".to_string(),
                    ),
                    PermissionDecision::AllowPermanent => (
                        PermissionBehavior::Allow,
                        "Allowed by persistent UI decision".to_string(),
                    ),
                };
                PermissionResponse::new(request.tool_use_id, behavior, Some(message))
            }
            Ok(Err(_)) => PermissionResponse::new(
                request.tool_use_id,
                self.default_behavior.clone(),
                Some("Permission request channel closed".to_string()),
            ),
            Err(_) => PermissionResponse::new(
                request.tool_use_id,
                self.default_behavior.clone(),
                Some("Permission request timed out".to_string()),
            ),
        }
    }

    /// Get pending permission count.
    pub async fn pending_count(&self) -> usize {
        self.pending_requests.load(Ordering::SeqCst)
    }

    async fn is_session_allowed(&self, tool_name: &str) -> bool {
        self.session_allowed_tools.lock().await.contains(tool_name)
    }
}

/// Get permission message for behavior.
pub fn permission_message(behavior: &PermissionBehavior) -> String {
    match behavior {
        PermissionBehavior::Allow => "Allowed".to_string(),
        PermissionBehavior::Deny => "Denied".to_string(),
        PermissionBehavior::Ask => "Ask".to_string(),
    }
}

/// Interactive sandbox permission resolver.
pub struct InteractiveSandboxPermissionResolver {
    /// UI callback for sandbox permission prompts.
    ui_callback: Option<SandboxPermissionUICallback>,
    /// Default allow when no callback.
    default_allow: bool,
    /// UI 响应超时。
    response_timeout: Duration,
    /// 当前正在等待 UI 决策的请求数。
    pending_requests: Arc<AtomicUsize>,
}

impl InteractiveSandboxPermissionResolver {
    /// Create a new sandbox permission resolver.
    pub fn new(default_allow: bool) -> Self {
        Self {
            ui_callback: None,
            default_allow,
            response_timeout: DEFAULT_PERMISSION_RESPONSE_TIMEOUT,
            pending_requests: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// Configure the fallback decision used when no UI callback is attached
    /// (or when a callback times out/its channel closes).
    ///
    /// The safe default remains `false` (deny). Callers that provide an
    /// alternate, non-interactive policy may opt in explicitly via this
    /// builder instead of relying on an implicit allow.
    pub fn with_default_allow(mut self, default_allow: bool) -> Self {
        self.default_allow = default_allow;
        self
    }

    /// Return the currently configured fallback decision.
    pub fn default_allow(&self) -> bool {
        self.default_allow
    }

    /// Set UI callback.
    pub fn with_ui_callback(mut self, callback: SandboxPermissionUICallback) -> Self {
        self.ui_callback = Some(callback);
        self
    }

    /// 设置 UI 响应超时。
    pub fn with_response_timeout(mut self, timeout: Duration) -> Self {
        self.response_timeout = timeout;
        self
    }

    /// 返回当前正在等待的沙箱权限请求数。
    pub fn pending_count(&self) -> usize {
        self.pending_requests.load(Ordering::SeqCst)
    }

    /// Resolve sandbox permission.
    pub async fn resolve(&self, request: SandboxPermissionRequest) -> SandboxPermissionResponse {
        let Some(ref callback) = self.ui_callback else {
            return SandboxPermissionResponse::from_request(&request, self.default_allow);
        };

        let rx = callback(request.clone());
        let _pending = PendingRequestGuard::new(Arc::clone(&self.pending_requests));

        match tokio::time::timeout(self.response_timeout, rx).await {
            Ok(Ok(allow)) => SandboxPermissionResponse::from_request(&request, allow),
            Ok(Err(_)) | Err(_) => {
                SandboxPermissionResponse::from_request(&request, self.default_allow)
            }
        }
    }
}

/// How the optional guardian (`poem_guardian::Guardian`) participates in
/// permission decisions. Only takes effect when a guardian is attached via
/// [`PermissionGate::with_guardian`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GuardianMode {
    /// Guardian is not consulted.
    #[default]
    Off,
    /// Guardian evaluates and logs its would-be verdict via tracing, but never
    /// changes the outcome; the existing UI/resolver flow decides.
    AuditOnly,
    /// Guardian verdicts are applied, but only to non-interactive requests
    /// (no UI callback attached). Interactive requests still go to the user.
    /// Sandbox overrides are never auto-approved in any mode.
    Enforce,
}

/// Permission gate for managing permission state.
pub struct PermissionGate {
    /// Current permission mode.
    mode: PermissionMode,
    /// Permission resolver.
    resolver: Arc<InteractivePermissionResolver>,
    /// Sandbox permission resolver.
    sandbox_resolver: Arc<InteractiveSandboxPermissionResolver>,
    /// Denied tools for this session.
    denied_tools: Arc<Mutex<std::collections::HashSet<String>>>,
    /// Allowed tools for this session.
    allowed_tools: Arc<Mutex<std::collections::HashSet<String>>>,
    /// Optional guardian consulted for risk evaluation (None = unchanged behavior).
    guardian: Option<Arc<Guardian>>,
    /// Guardian mode; only meaningful when `guardian` is Some.
    guardian_mode: GuardianMode,
    /// True once a UI callback has been attached (interactive gate).
    interactive: bool,
}

/// Permission mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    /// Accept all without prompting.
    AcceptEdits,
    /// Plan mode - read only.
    Plan,
    /// Default - prompt for each.
    Default,
    /// Interactive - always prompt.
    Interactive,
}

impl PermissionGate {
    /// Create a new permission gate.
    pub fn new(mode: PermissionMode) -> Self {
        Self {
            mode,
            resolver: Arc::new(InteractivePermissionResolver::new(PermissionBehavior::Deny)),
            sandbox_resolver: Arc::new(InteractiveSandboxPermissionResolver::new(false)),
            denied_tools: Arc::new(Mutex::new(std::collections::HashSet::new())),
            allowed_tools: Arc::new(Mutex::new(std::collections::HashSet::new())),
            guardian: None,
            guardian_mode: GuardianMode::Off,
            interactive: false,
        }
    }

    /// Attach a guardian and choose how its verdicts are used. Without this
    /// call the gate behaves exactly as before.
    pub fn with_guardian(mut self, guardian: Arc<Guardian>, mode: GuardianMode) -> Self {
        self.guardian = Some(guardian);
        self.guardian_mode = mode;
        self
    }

    /// Current guardian mode (`Off` when no guardian is attached).
    pub fn guardian_mode(&self) -> GuardianMode {
        if self.guardian.is_some() {
            self.guardian_mode
        } else {
            GuardianMode::Off
        }
    }

    /// Construct a gate with an explicit fallback for sandbox requests when
    /// no UI callback is available. The regular [`Self::new`] constructor
    /// keeps the secure deny-by-default behavior.
    pub fn new_with_sandbox_default(mode: PermissionMode, default_allow: bool) -> Self {
        Self {
            mode,
            resolver: Arc::new(InteractivePermissionResolver::new(PermissionBehavior::Deny)),
            sandbox_resolver: Arc::new(InteractiveSandboxPermissionResolver::new(default_allow)),
            denied_tools: Arc::new(Mutex::new(std::collections::HashSet::new())),
            allowed_tools: Arc::new(Mutex::new(std::collections::HashSet::new())),
            guardian: None,
            guardian_mode: GuardianMode::Off,
            interactive: false,
        }
    }

    /// Set the sandbox fallback decision for this gate. This only affects
    /// requests handled without a UI callback; interactive callbacks still
    /// always prompt and determine the final result.
    pub fn with_sandbox_default_allow(mut self, default_allow: bool) -> Self {
        self.sandbox_resolver = Arc::new(InteractiveSandboxPermissionResolver::new(default_allow));
        self
    }

    /// Set permission UI callbacks.
    pub fn set_ui_callbacks(
        &mut self,
        permission_callback: PermissionUICallback,
        sandbox_callback: SandboxPermissionUICallback,
    ) {
        self.resolver = Arc::new(
            InteractivePermissionResolver::new(PermissionBehavior::Deny)
                .with_ui_callback(permission_callback),
        );
        self.sandbox_resolver = Arc::new(
            InteractiveSandboxPermissionResolver::new(false).with_ui_callback(sandbox_callback),
        );
        self.interactive = true;
    }

    /// Get current permission mode.
    pub fn mode(&self) -> PermissionMode {
        self.mode
    }

    /// Set permission mode.
    pub fn set_mode(&mut self, mode: PermissionMode) {
        self.mode = mode;
    }

    /// Check if a tool is allowed (based on session decisions).
    pub async fn is_tool_allowed(&self, tool_name: &str) -> Option<bool> {
        let denied = self.denied_tools.lock().await;
        let allowed = self.allowed_tools.lock().await;

        if denied.contains(tool_name) {
            return Some(false);
        }
        if allowed.contains(tool_name) {
            return Some(true);
        }
        None
    }

    /// Mark a tool as denied for this session.
    pub async fn deny_tool(&self, tool_name: impl Into<String>) {
        let tool_name = tool_name.into();
        self.denied_tools.lock().await.insert(tool_name.clone());
        self.allowed_tools.lock().await.remove(&tool_name);
    }

    /// Mark a tool as allowed for this session.
    pub async fn allow_tool(&self, tool_name: impl Into<String>) {
        let tool_name = tool_name.into();
        self.allowed_tools.lock().await.insert(tool_name.clone());
        self.denied_tools.lock().await.remove(&tool_name);
    }

    /// Request permission for a tool use.
    pub async fn request_permission(&self, request: PermissionRequest) -> PermissionResponse {
        // 首先检查会话决策
        let tool_name = &request.tool_name;
        if let Some(allowed) = self.is_tool_allowed(tool_name).await {
            return PermissionResponse::new(
                request.tool_use_id,
                if allowed {
                    PermissionBehavior::Allow
                } else {
                    PermissionBehavior::Deny
                },
                None,
            );
        }

        if self.resolver.is_session_allowed(tool_name).await {
            return PermissionResponse::new(
                request.tool_use_id,
                PermissionBehavior::Allow,
                Some("allowed by session approval".to_string()),
            );
        }

        if self.mode == PermissionMode::Plan {
            let read_only = is_read_only_tool(tool_name);
            return PermissionResponse::new(
                request.tool_use_id,
                if read_only {
                    PermissionBehavior::Allow
                } else {
                    PermissionBehavior::Deny
                },
                Some(if read_only {
                    "Read-only tool in plan mode".to_string()
                } else {
                    "Plan mode only allows read-only tools".to_string()
                }),
            );
        }

        if self.mode == PermissionMode::AcceptEdits
            && (is_read_only_tool(tool_name) || is_edit_tool(tool_name))
        {
            return PermissionResponse::new(
                request.tool_use_id,
                PermissionBehavior::Allow,
                Some("Read or edit tool in accept-edit mode".to_string()),
            );
        }

        // Guardian: audit-only logs and continues; enforce applies verdicts to
        // non-interactive requests only.
        if let Some(allow) = self.guardian_decision(|| guardian_request_for_tool(&request)) {
            return PermissionResponse::new(
                request.tool_use_id,
                if allow {
                    PermissionBehavior::Allow
                } else {
                    PermissionBehavior::Deny
                },
                Some(if allow {
                    "Allowed by guardian policy".to_string()
                } else {
                    "Denied by guardian policy".to_string()
                }),
            );
        }

        // Use resolver
        let response = self.resolver.resolve(request.clone()).await;

        response
    }

    /// Request sandbox permission.
    ///
    /// Sandbox overrides are treated as high risk by the guardian and are
    /// never auto-approved by it in any mode.
    pub async fn request_sandbox_permission(
        &self,
        request: SandboxPermissionRequest,
    ) -> SandboxPermissionResponse {
        if let Some(allow) = self.guardian_decision(|| guardian_request_for_sandbox(&request)) {
            return SandboxPermissionResponse::from_request(&request, allow);
        }
        self.sandbox_resolver.resolve(request).await
    }

    /// Evaluate the guardian for one request. Returns `Some(allow)` only when
    /// `Enforce` is active, the gate is non-interactive, and the guardian gives
    /// a definitive verdict. Always logs the verdict when a guardian is
    /// attached and the mode is not `Off`.
    fn guardian_decision(&self, build: impl FnOnce() -> GuardianApprovalRequest) -> Option<bool> {
        let guardian = self.guardian.as_ref()?;
        if self.guardian_mode == GuardianMode::Off {
            return None;
        }
        let request = build();
        let verdict = guardian.evaluate(&request);
        let never_approve = request.operation_type.never_auto_approve();
        tracing::info!(
            target: "poem_core::permission_gate",
            guardian_mode = ?self.guardian_mode,
            request_id = %request.id,
            operation = ?request.operation_type,
            interactive = self.interactive,
            verdict = ?verdict,
            "guardian would-be decision"
        );

        if self.guardian_mode != GuardianMode::Enforce || self.interactive {
            return None;
        }
        match verdict {
            GuardianVerdict::AutoApprove if !never_approve => Some(true),
            GuardianVerdict::AutoApprove => None,
            GuardianVerdict::AutoDeny { .. } => Some(false),
            GuardianVerdict::Ask => None,
        }
    }
}

/// Map a tool permission request to a guardian approval request.
fn guardian_request_for_tool(request: &PermissionRequest) -> GuardianApprovalRequest {
    let operation_type = match request.tool_name.as_str() {
        "Shell" | "Bash" | "PowerShell" => ApprovalType::Shell,
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "ApplyPatch" => ApprovalType::ApplyPatch,
        name if name.starts_with("mcp__") || name.starts_with("Mcp") => ApprovalType::McpToolCall,
        _ => ApprovalType::RequestPermissions,
    };
    GuardianApprovalRequest {
        id: request.tool_use_id.as_str().to_string(),
        operation_type,
        cwd: PathBuf::new(),
        permissions: vec![format!("tool.{}", request.tool_name)],
        justification: request.reason.clone(),
        context: serde_json::json!({
            "toolName": request.tool_name,
            "sessionId": request.session_id.as_str(),
            "toolInputJson": request.tool_input_json,
        }),
        timestamp: chrono::Utc::now().to_rfc3339(),
    }
}

/// Map a sandbox permission request to a guardian approval request. Sandbox
/// access is always the high-risk `SandboxOverride` type.
fn guardian_request_for_sandbox(request: &SandboxPermissionRequest) -> GuardianApprovalRequest {
    GuardianApprovalRequest {
        id: request.request_id.clone(),
        operation_type: ApprovalType::SandboxOverride,
        cwd: PathBuf::new(),
        permissions: vec!["sandbox.override".to_string()],
        justification: request.reason.clone().unwrap_or_default(),
        context: serde_json::json!({
            "host": request.host,
            "path": request.path,
            "operation": request.operation,
            "toolName": request.tool_name,
        }),
        timestamp: chrono::Utc::now().to_rfc3339(),
    }
}

/// Audit-only guardian decorator for the **production** permission path.
///
/// `real_loop` authorizes tools through [`crate::PermissionResolver`], not through
/// [`PermissionGate`]. This wrapper sits around the real resolver, logs what the
/// rule-based guardian would have decided (tracing target
/// `poem_core::permission_gate`), and then returns the inner resolver's response
/// unchanged. It never approves or denies anything itself.
pub struct GuardianAuditResolver {
    inner: Box<dyn crate::real_loop::PermissionResolver>,
    guardian: Arc<Guardian>,
}

impl GuardianAuditResolver {
    /// Wrap `inner`, auditing every request with `guardian`.
    pub fn new(
        inner: Box<dyn crate::real_loop::PermissionResolver>,
        guardian: Arc<Guardian>,
    ) -> Self {
        Self { inner, guardian }
    }
}

impl crate::real_loop::PermissionResolver for GuardianAuditResolver {
    fn resolve(
        &self,
        request: &PermissionRequest,
        fallback: &PermissionBehavior,
    ) -> PermissionResponse {
        let guardian_request = guardian_request_for_tool(request);
        let verdict = self.guardian.evaluate(&guardian_request);
        let response = self.inner.resolve(request, fallback);
        tracing::info!(
            target: "poem_core::permission_gate",
            request_id = %guardian_request.id,
            operation = ?guardian_request.operation_type,
            tool = %request.tool_name,
            guardian_verdict = ?verdict,
            actual_behavior = ?response.behavior,
            "guardian audit (permission)"
        );
        response
    }

    fn uses_live_configuration(&self) -> bool {
        self.inner.uses_live_configuration()
    }

    fn live_configuration_changed(&self) -> bool {
        self.inner.live_configuration_changed()
    }

    fn requires_policy_evaluation(&self, tool_use: &poem_protocol::ToolUse) -> bool {
        self.inner.requires_policy_evaluation(tool_use)
    }
}

/// Audit-only guardian decorator for sandbox/network permission requests.
/// Sandbox access is always audited as the high-risk `SandboxOverride` type.
pub struct GuardianAuditSandboxResolver {
    inner: Box<dyn crate::real_loop::SandboxPermissionResolver>,
    guardian: Arc<Guardian>,
}

impl GuardianAuditSandboxResolver {
    /// Wrap `inner`, auditing every sandbox request with `guardian`.
    pub fn new(
        inner: Box<dyn crate::real_loop::SandboxPermissionResolver>,
        guardian: Arc<Guardian>,
    ) -> Self {
        Self { inner, guardian }
    }
}

impl crate::real_loop::SandboxPermissionResolver for GuardianAuditSandboxResolver {
    fn resolve(&self, request: &SandboxPermissionRequest) -> SandboxPermissionResponse {
        let guardian_request = guardian_request_for_sandbox(request);
        let verdict = self.guardian.evaluate(&guardian_request);
        let response = self.inner.resolve(request);
        tracing::info!(
            target: "poem_core::permission_gate",
            request_id = %guardian_request.id,
            host = %request.host,
            guardian_verdict = ?verdict,
            "guardian audit (sandbox)"
        );
        response
    }
}

/// Check if a tool is read-only.
fn is_read_only_tool(tool_name: &str) -> bool {
    poem_protocol::permission::is_read_only_tool_name(tool_name)
}

fn is_edit_tool(tool_name: &str) -> bool {
    poem_protocol::permission::is_edit_tool_name(tool_name)
}

// Production authorization is performed by real_loop's PermissionResolver and
// execute_prepared_tool boundary. Do not add disconnected approval helpers here:
// a helper with no execution-path caller provides no enforcement.

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::{SessionId, ToolUseId};

    #[tokio::test]
    async fn test_permission_gate_allow_tool() {
        let gate = PermissionGate::new(PermissionMode::Default);
        gate.allow_tool("Bash").await;

        let response = gate
            .request_permission(PermissionRequest {
                session_id: SessionId::new("test-session").unwrap(),
                tool_use_id: ToolUseId::new("test-1").unwrap(),
                tool_name: "Bash".to_string(),
                reason: "Test request".to_string(),
                tool_input_json: None,
                permission_updates_json: None,
                worker_name: None,
            })
            .await;

        assert!(matches!(response.behavior, PermissionBehavior::Allow));
    }

    #[tokio::test]
    async fn test_permission_gate_deny_tool() {
        let gate = PermissionGate::new(PermissionMode::Default);
        gate.deny_tool("Write").await;

        let response = gate
            .request_permission(PermissionRequest {
                session_id: SessionId::new("test-session").unwrap(),
                tool_use_id: ToolUseId::new("test-1").unwrap(),
                tool_name: "Write".to_string(),
                reason: "Test request".to_string(),
                tool_input_json: None,
                permission_updates_json: None,
                worker_name: None,
            })
            .await;

        assert!(matches!(response.behavior, PermissionBehavior::Deny));
    }

    #[tokio::test]
    async fn test_accept_edit_mode_read_only() {
        let gate = PermissionGate::new(PermissionMode::AcceptEdits);

        let response = gate
            .request_permission(PermissionRequest {
                session_id: SessionId::new("test-session").unwrap(),
                tool_use_id: ToolUseId::new("test-1").unwrap(),
                tool_name: "Read".to_string(),
                reason: "Test request".to_string(),
                tool_input_json: None,
                permission_updates_json: None,
                worker_name: None,
            })
            .await;

        assert!(matches!(response.behavior, PermissionBehavior::Allow));
    }

    #[tokio::test]
    async fn permission_mode_switch_changes_authoritative_behavior_immediately() {
        let mut gate = PermissionGate::new(PermissionMode::Default);
        let request = |id: &str, tool: &str| PermissionRequest {
            session_id: SessionId::new("mode-switch-session").unwrap(),
            tool_use_id: ToolUseId::new(id).unwrap(),
            tool_name: tool.to_string(),
            reason: "mode switch test".to_string(),
            tool_input_json: Some("{}".to_string()),
            permission_updates_json: None,
            worker_name: None,
        };

        assert_eq!(
            gate.request_permission(request("default-write", "Write"))
                .await
                .behavior,
            PermissionBehavior::Deny
        );
        gate.set_mode(PermissionMode::AcceptEdits);
        assert_eq!(
            gate.request_permission(request("accept-write", "Write"))
                .await
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(
            gate.request_permission(request("accept-shell", "Bash"))
                .await
                .behavior,
            PermissionBehavior::Deny
        );
        gate.set_mode(PermissionMode::Plan);
        assert_eq!(
            gate.request_permission(request("plan-read", "Read"))
                .await
                .behavior,
            PermissionBehavior::Allow
        );
        assert_eq!(
            gate.request_permission(request("plan-write", "Write"))
                .await
                .behavior,
            PermissionBehavior::Deny
        );
    }

    #[tokio::test]
    async fn one_time_allow_is_not_promoted_to_session_allow() {
        let permission_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&permission_requests);
        let permission_callback: PermissionUICallback = Arc::new(move |_request| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (tx, rx) = oneshot::channel();
            tx.send(PermissionDecision::Allow).unwrap();
            rx
        });
        let sandbox_callback: SandboxPermissionUICallback = Arc::new(move |_request| {
            let (tx, rx) = oneshot::channel();
            tx.send(false).unwrap();
            rx
        });
        let mut gate = PermissionGate::new(PermissionMode::Default);
        gate.set_ui_callbacks(permission_callback, sandbox_callback);

        for index in 0..2 {
            let response = gate
                .request_permission(PermissionRequest {
                    session_id: SessionId::new("test-session").unwrap(),
                    tool_use_id: ToolUseId::new(format!("test-once-{index}")).unwrap(),
                    tool_name: "Write".to_string(),
                    reason: "Test one-time approval".to_string(),
                    tool_input_json: None,
                    permission_updates_json: None,
                    worker_name: None,
                })
                .await;
            assert_eq!(response.behavior, PermissionBehavior::Allow);
        }

        assert_eq!(
            permission_requests.load(std::sync::atomic::Ordering::SeqCst),
            2
        );
        assert_eq!(gate.is_tool_allowed("Write").await, None);
    }

    #[tokio::test]
    async fn session_allow_is_reused_without_reprompting() {
        let permission_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&permission_requests);
        let permission_callback: PermissionUICallback = Arc::new(move |_request| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (tx, rx) = oneshot::channel();
            tx.send(PermissionDecision::AllowSession).unwrap();
            rx
        });
        let sandbox_callback: SandboxPermissionUICallback = Arc::new(move |_request| {
            let (tx, rx) = oneshot::channel();
            tx.send(false).unwrap();
            rx
        });
        let mut gate = PermissionGate::new(PermissionMode::Default);
        gate.set_ui_callbacks(permission_callback, sandbox_callback);

        for index in 0..2 {
            let response = gate
                .request_permission(PermissionRequest {
                    session_id: SessionId::new("test-session").unwrap(),
                    tool_use_id: ToolUseId::new(format!("test-session-{index}")).unwrap(),
                    tool_name: "Write".to_string(),
                    reason: "Test session approval".to_string(),
                    tool_input_json: None,
                    permission_updates_json: None,
                    worker_name: None,
                })
                .await;
            assert_eq!(response.behavior, PermissionBehavior::Allow);
        }

        assert_eq!(
            permission_requests.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }

    #[tokio::test]
    async fn sandbox_permission_without_ui_fails_closed() {
        let gate = PermissionGate::new(PermissionMode::Default);
        let response = gate
            .request_sandbox_permission(SandboxPermissionRequest::new(
                "sandbox-request",
                "example.com",
            ))
            .await;
        assert!(!response.allow);
    }

    #[tokio::test]
    async fn sandbox_permission_explicit_default_can_allow_without_ui() {
        let gate = PermissionGate::new_with_sandbox_default(PermissionMode::Default, true);
        let response = gate
            .request_sandbox_permission(SandboxPermissionRequest::new(
                "sandbox-request-allow",
                "example.com",
            ))
            .await;
        assert!(response.allow);
    }

    #[tokio::test]
    async fn sandbox_permission_ui_callback_overrides_fallback_default() {
        let callback_invoked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&callback_invoked);
        let sandbox_callback: SandboxPermissionUICallback = Arc::new(move |_request| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (tx, rx) = oneshot::channel();
            tx.send(false).unwrap();
            rx
        });
        let mut gate = PermissionGate::new_with_sandbox_default(PermissionMode::Default, true);
        let permission_callback: PermissionUICallback = Arc::new(|_request| {
            let (tx, rx) = oneshot::channel();
            tx.send(PermissionDecision::Allow).unwrap();
            rx
        });
        gate.set_ui_callbacks(permission_callback, sandbox_callback);

        let response = gate
            .request_sandbox_permission(SandboxPermissionRequest::new(
                "sandbox-request-ui",
                "example.com",
            ))
            .await;
        assert!(!response.allow);
        assert_eq!(
            callback_invoked.load(std::sync::atomic::Ordering::SeqCst),
            1
        );
    }

    #[tokio::test]
    async fn interactive_permission_pending_count_tracks_waiting_callback() {
        let sender = Arc::new(std::sync::Mutex::new(None));
        let sender_for_callback = Arc::clone(&sender);
        let resolver = Arc::new(
            InteractivePermissionResolver::new(PermissionBehavior::Deny).with_ui_callback(
                Arc::new(move |_| {
                    let (tx, rx) = oneshot::channel();
                    *sender_for_callback.lock().unwrap() = Some(tx);
                    rx
                }),
            ),
        );
        let resolver_for_task = Arc::clone(&resolver);
        let task = tokio::spawn(async move {
            resolver_for_task
                .resolve(PermissionRequest {
                    session_id: SessionId::new("pending-session").unwrap(),
                    tool_use_id: ToolUseId::new("pending-tool").unwrap(),
                    tool_name: "Write".to_string(),
                    reason: "test pending count".to_string(),
                    tool_input_json: None,
                    permission_updates_json: None,
                    worker_name: None,
                })
                .await
        });
        tokio::task::yield_now().await;
        assert_eq!(resolver.pending_count().await, 1);
        sender
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .send(PermissionDecision::Allow)
            .unwrap();
        assert_eq!(task.await.unwrap().behavior, PermissionBehavior::Allow);
        assert_eq!(resolver.pending_count().await, 0);
    }

    #[test]
    fn guardian_audit_resolvers_never_change_inner_responses() {
        use crate::real_loop::{
            PermissionResolver, SandboxPermissionResolver, StaticPermissionResolver,
            StaticSandboxPermissionResolver,
        };
        let guardian = Arc::new(Guardian::new(poem_guardian::GuardianPolicy::default()));
        let audited =
            GuardianAuditResolver::new(Box::new(StaticPermissionResolver), guardian.clone());
        let request = PermissionRequest::new(
            SessionId::new("s-audit").unwrap(),
            ToolUseId::new("tool-audit").unwrap(),
            "Bash",
            "run a command",
        );
        for fallback in [
            PermissionBehavior::Allow,
            PermissionBehavior::Deny,
            PermissionBehavior::Ask,
        ] {
            let plain = StaticPermissionResolver.resolve(&request, &fallback);
            let wrapped = audited.resolve(&request, &fallback);
            assert_eq!(
                format!("{:?}", plain.behavior),
                format!("{:?}", wrapped.behavior)
            );
        }
        let sandbox =
            GuardianAuditSandboxResolver::new(Box::new(StaticSandboxPermissionResolver), guardian);
        let sandbox_request = SandboxPermissionRequest::new("sandbox-audit", "example.com");
        assert!(
            !sandbox.resolve(&sandbox_request).allow,
            "static resolver denies; audit must not flip it"
        );
    }

    fn guardian_test_gate(mode: GuardianMode, default_allow: bool) -> PermissionGate {
        PermissionGate::new_with_sandbox_default(PermissionMode::Default, default_allow)
            .with_guardian(Arc::new(poem_guardian::Guardian::with_defaults()), mode)
    }

    fn read_only_request(id: &str) -> PermissionRequest {
        PermissionRequest {
            session_id: SessionId::new("guardian-session").unwrap(),
            tool_use_id: ToolUseId::new(id).unwrap(),
            tool_name: "Shell".to_string(),
            reason: "guardian test".to_string(),
            tool_input_json: Some("{}".to_string()),
            permission_updates_json: None,
            worker_name: None,
        }
    }

    #[tokio::test]
    async fn guardian_defaults_to_off_and_is_unchanged() {
        let gate = PermissionGate::new(PermissionMode::Default);
        assert_eq!(gate.guardian_mode(), GuardianMode::Off);
        let response = gate
            .request_permission(read_only_request("guardian-off"))
            .await;
        assert_eq!(response.behavior, PermissionBehavior::Deny);
    }

    #[tokio::test]
    async fn audit_only_never_changes_permission_outcome() {
        // Guardian would auto-approve/deny some requests, but AuditOnly must
        // not alter the outcome: with no UI, the resolver default (Deny) applies.
        let gate = guardian_test_gate(GuardianMode::AuditOnly, true);
        let response = gate
            .request_permission(read_only_request("audit-shell"))
            .await;
        assert_eq!(response.behavior, PermissionBehavior::Deny);
        assert_eq!(response.message.as_deref(), Some("Denied"));
    }

    #[tokio::test]
    async fn audit_only_sandbox_override_still_uses_fallback() {
        let gate = guardian_test_gate(GuardianMode::AuditOnly, true);
        let response = gate
            .request_sandbox_permission(SandboxPermissionRequest::new(
                "audit-sandbox",
                "example.com",
            ))
            .await;
        assert!(response.allow, "AuditOnly must not change sandbox fallback");
    }

    #[tokio::test]
    async fn enforce_defers_to_normal_flow_when_guardian_asks() {
        // Shell (risk 3) is not below the default threshold of 2, so the
        // guardian returns Ask and the normal flow decides: deny without UI.
        let gate = guardian_test_gate(GuardianMode::Enforce, false);
        let response = gate
            .request_permission(read_only_request("enforce-shell"))
            .await;
        assert_eq!(response.behavior, PermissionBehavior::Deny);
    }

    #[tokio::test]
    async fn enforce_never_bypasses_interactive_ui() {
        let callback_invoked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = Arc::clone(&callback_invoked);
        let permission_callback: PermissionUICallback = Arc::new(move |_request| {
            seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (tx, rx) = oneshot::channel();
            tx.send(PermissionDecision::Deny { reason: None }).unwrap();
            rx
        });
        let sandbox_callback: SandboxPermissionUICallback = Arc::new(|_request| {
            let (tx, rx) = oneshot::channel();
            tx.send(false).unwrap();
            rx
        });
        let mut gate = guardian_test_gate(GuardianMode::Enforce, false);
        gate.set_ui_callbacks(permission_callback, sandbox_callback);
        let response = gate
            .request_permission(read_only_request("enforce-ui"))
            .await;
        assert_eq!(response.behavior, PermissionBehavior::Deny);
        assert_eq!(
            callback_invoked.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "interactive requests must still reach the UI"
        );
    }

    #[tokio::test]
    async fn sandbox_override_is_never_auto_approved_by_guardian() {
        // Even with an allow-everything fallback and Enforce, the guardian
        // must not grant a sandbox override. Non-interactive: the guardian
        // treats it as high risk (deny), so the explicit allow is overridden.
        // AuditOnly: outcome is the untouched fallback (allow=true here).
        let audit = guardian_test_gate(GuardianMode::AuditOnly, true);
        let response = audit
            .request_sandbox_permission(SandboxPermissionRequest::new(
                "sandbox-guard-audit",
                "example.com",
            ))
            .await;
        assert!(response.allow);

        // Enforce: guardian classifies as high risk and denies (never approves).
        let enforce = guardian_test_gate(GuardianMode::Enforce, true);
        let response = enforce
            .request_sandbox_permission(SandboxPermissionRequest::new(
                "sandbox-guard-enforce",
                "example.com",
            ))
            .await;
        assert!(
            !response.allow,
            "Enforce must not auto-approve sandbox override"
        );
        // Verify the mapping itself never yields AutoApprove.
        let guardian = poem_guardian::Guardian::with_defaults();
        let req = guardian_request_for_sandbox(&SandboxPermissionRequest::new("x", "h"));
        assert_ne!(guardian.evaluate(&req), GuardianVerdict::AutoApprove);
    }

    #[tokio::test]
    async fn interactive_permission_timeout_fails_closed_and_clears_pending_count() {
        let resolver = InteractivePermissionResolver::new(PermissionBehavior::Deny)
            .with_response_timeout(Duration::from_millis(5))
            .with_ui_callback(Arc::new(|_| {
                let (tx, rx) = oneshot::channel();
                std::mem::forget(tx);
                rx
            }));

        let response = resolver
            .resolve(PermissionRequest {
                session_id: SessionId::new("timeout-session").unwrap(),
                tool_use_id: ToolUseId::new("timeout-tool").unwrap(),
                tool_name: "Write".to_string(),
                reason: "test timeout".to_string(),
                tool_input_json: None,
                permission_updates_json: None,
                worker_name: None,
            })
            .await;

        assert_eq!(response.behavior, PermissionBehavior::Deny);
        assert_eq!(
            response.message.as_deref(),
            Some("Permission request timed out")
        );
        assert_eq!(resolver.pending_count().await, 0);
    }
}
