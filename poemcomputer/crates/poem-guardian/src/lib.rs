//! Guardian 审批系统，用于高风险操作。
//!
//! **当前状态：部分接入，默认不改变结果。**
//!
//! - `poem-core::PermissionGate` 可选持有一个 `Guardian`（`with_guardian` +
//!   `GuardianMode`）。未配置时（默认）本 crate 不产生任何效果。
//! - `AuditOnly`：对权限请求调用 [`Guardian::evaluate`] 并用 tracing 记录“将会如何
//!   决定”，随后继续原有 UI 流程，结果不变。
//! - `Enforce`：仅在非交互（无 UI 回调）时按阈值自动批准/拒绝；有 UI 时仍交由用户。
//! - 沙箱覆盖请求（`request_sandbox_permission`）映射为 [`ApprovalType::SandboxOverride`]
//!   （风险 5），任何模式下都不会被 guardian 自动批准。
//! - `real_loop` 工具执行路径未调用本 crate；`request_approval`（带回调的 HITL）
//!   在仓库内仍没有生产调用者。在把它接入工具调度之前，不要把本 crate 当作唯一安全边界；
//!   `request_approval` 的默认策略在无回调时返回 Deny。
//!
//! 为可能产生显著副作用的操作提供人工参与（HITL）审批：
//!
//! - **Shell**：Shell 命令执行
//! - **ExecCommand**：直接可执行文件调用
//! - **Execve**：进程替换
//! - **ApplyPatch**：文件补丁应用
//! - **NetworkAccess**：网络访问请求
//! - **McpToolCall**：MCP 工具调用
//! - **RequestPermissions**：权限请求
//!
//! ## 用法
//!
//! ```rust,ignore
//! use poem_guardian::{Guardian, GuardianApprovalRequest, ApprovalType};
//!
//! let guardian = Guardian::new(Default::default());
//!
//! let request = GuardianApprovalRequest {
//!     id: "req-123".to_string(),
//!     operation_type: ApprovalType::Shell,
//!     cwd: "/path/to/project".into(),
//!     permissions: vec!["fs.read".to_string()],
//!     justification: "Reading project files".to_string(),
//!     context: serde_json::json!({"command": "ls -la"}),
//! };
//!
//! let decision = guardian.request_approval(request).await?;
//! match decision {
//!     ApprovalDecision::Approved => { /* 继续执行 */ }
//!     ApprovalDecision::Denied { reason } => { /* 中止 */ }
//!     ApprovalDecision::Timeout => { /* 回退行为 */ }
//! }
//! ```

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::RwLock;

/// 审批请求类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum ApprovalType {
    /// Shell 命令执行。
    Shell,
    /// 直接可执行文件调用。
    ExecCommand,
    /// 进程替换（execve）。
    Execve,
    /// 文件补丁应用。
    ApplyPatch,
    /// 网络访问请求。
    NetworkAccess,
    /// MCP 工具调用。
    McpToolCall,
    /// 权限请求。
    RequestPermissions,
    /// 沙箱覆盖（`dangerouslyDisableSandbox` / 沙箱外访问）。永远不会被自动批准。
    SandboxOverride,
}

impl ApprovalType {
    /// 获取人类可读的标签。
    pub fn label(&self) -> &'static str {
        match self {
            ApprovalType::Shell => "Shell Command",
            ApprovalType::ExecCommand => "Execute Command",
            ApprovalType::Execve => "Process Replacement",
            ApprovalType::ApplyPatch => "Apply Patch",
            ApprovalType::NetworkAccess => "Network Access",
            ApprovalType::McpToolCall => "MCP Tool Call",
            ApprovalType::RequestPermissions => "Request Permissions",
            ApprovalType::SandboxOverride => "Sandbox Override",
        }
    }

    /// 获取默认风险级别（1-5）。
    pub fn default_risk_level(&self) -> u8 {
        match self {
            ApprovalType::Shell => 3,
            ApprovalType::ExecCommand => 4,
            ApprovalType::Execve => 5,
            ApprovalType::ApplyPatch => 3,
            ApprovalType::NetworkAccess => 2,
            ApprovalType::McpToolCall => 3,
            ApprovalType::RequestPermissions => 4,
            ApprovalType::SandboxOverride => 5,
        }
    }

    /// 该类型是否永远不允许被自动批准（无论策略或按类型覆盖如何配置）。
    pub fn never_auto_approve(&self) -> bool {
        matches!(self, ApprovalType::SandboxOverride)
    }
}

/// 纯函数式的策略评估结果（不修改统计、不调用回调）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardianVerdict {
    /// 策略允许自动批准。
    AutoApprove,
    /// 策略要求自动拒绝。
    AutoDeny {
        /// 拒绝原因。
        reason: String,
    },
    /// 策略无法自动决定，需要用户/回调决定。
    Ask,
}

/// Guardian 审批请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuardianApprovalRequest {
    /// 唯一请求 ID。
    pub id: String,
    /// 操作类型。
    pub operation_type: ApprovalType,
    /// 操作的工作目录。
    pub cwd: PathBuf,
    /// 请求的权限列表。
    pub permissions: Vec<String>,
    /// 人类可读的审批理由。
    pub justification: String,
    /// 附加上下文（操作特定的）。
    #[serde(default)]
    pub context: serde_json::Value,
    /// 请求时间戳（ISO 8601）。
    #[serde(default = "default_timestamp")]
    pub timestamp: String,
}

fn default_timestamp() -> String {
    chrono::Utc::now().to_rfc3339()
}

/// 审批决定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum ApprovalDecision {
    /// 批准继续执行。
    Approved,
    /// 已拒绝，并附带原因。
    Denied {
        /// 拒绝原因。
        reason: String,
    },
    /// 等待响应超时。
    Timeout,
}

/// Guardian 策略配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuardianPolicy {
    /// 审批请求的默认超时时间（秒）。
    pub default_timeout_secs: u64,
    /// 风险级别低于此值的操作自动批准。
    pub auto_approve_below_risk: u8,
    /// 风险级别高于此值的操作自动拒绝。
    pub auto_deny_above_risk: u8,
    /// 按操作类型的策略覆盖。
    #[serde(default)]
    pub per_type_policy: HashMap<String, TypePolicy>,
}

impl Default for GuardianPolicy {
    fn default() -> Self {
        Self {
            default_timeout_secs: 90,
            auto_approve_below_risk: 2,
            auto_deny_above_risk: 5,
            per_type_policy: HashMap::new(),
        }
    }
}

/// 按类型的策略覆盖。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TypePolicy {
    /// 自动批准此类型（跳过用户交互）。
    pub auto_approve: bool,
    /// 自动拒绝此类型。
    pub auto_deny: bool,
    /// 自定义超时时间（秒）。
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

/// Guardian 审批回调函数类型。
pub type ApprovalCallback = Arc<dyn Fn(GuardianApprovalRequest) -> ApprovalDecision + Send + Sync>;

/// Guardian 错误类型。
///
/// 错误代码占用 poem-guardian 范围 0xP000X001–0xP000X004。每个变体在其
/// `#[error(...)]` 显示字符串中内联携带代码，`error_code()` 返回相同的
/// 稳定字符串供机器检索——与每个兄弟 crate 的错误类型使用的约定一致。
#[derive(Debug, thiserror::Error)]
pub enum GuardianError {
    /// 策略评估失败。
    #[error("[0xP000X001] 策略评估失败: {0}")]
    PolicyError(String),

    /// 审批请求失败。
    #[error("[0xP000X002] 审批请求失败: {0}")]
    RequestFailed(String),

    /// 等待审批超时。
    #[error("[0xP000X003] 等待审批超时")]
    Timeout,

    /// 操作被拒绝。
    #[error("[0xP000X004] 操作被拒绝: {0}")]
    Denied(String),
}

impl GuardianError {
    /// 返回稳定错误代码；调用方应依赖此值，
    /// 而非解析显示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            GuardianError::PolicyError(_) => "0xP000X001",
            GuardianError::RequestFailed(_) => "0xP000X002",
            GuardianError::Timeout => "0xP000X003",
            GuardianError::Denied(_) => "0xP000X004",
        }
    }
}

/// Guardian 审批系统。
///
/// 管理高风险操作的人工参与审批。
pub struct Guardian {
    /// 策略配置。
    policy: GuardianPolicy,
    /// 用户提供的审批回调。
    callback: RwLock<Option<ApprovalCallback>>,
    /// 统计信息。
    stats: RwLock<GuardianStats>,
}

/// Guardian 统计信息。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GuardianStats {
    /// 总审批请求数。
    pub total_requests: u64,
    /// 已批准数。
    pub approved: u64,
    /// 已拒绝数。
    pub denied: u64,
    /// 超时数。
    pub timeouts: u64,
    /// 自动批准数。
    pub auto_approved: u64,
    /// 自动拒绝数。
    pub auto_denied: u64,
}

impl Guardian {
    /// 使用给定策略创建 Guardian。
    pub fn new(policy: GuardianPolicy) -> Self {
        Self {
            policy,
            callback: RwLock::new(None),
            stats: RwLock::new(GuardianStats::default()),
        }
    }

    /// 使用默认策略创建。
    pub fn with_defaults() -> Self {
        Self::new(GuardianPolicy::default())
    }

    /// 设置用于用户交互的审批回调。
    pub async fn set_callback(&self, callback: ApprovalCallback) {
        let mut cb = self.callback.write().await;
        *cb = Some(callback);
    }

    /// 请求操作审批。
    ///
    /// 返回决定（Approved/Denied/Timeout）。
    pub async fn request_approval(
        &self,
        request: GuardianApprovalRequest,
    ) -> Result<ApprovalDecision, GuardianError> {
        // 更新统计信息
        {
            let mut stats = self.stats.write().await;
            stats.total_requests += 1;
        }

        // 检查策略以自动批准/拒绝
        if let Some(decision) = self.check_policy(&request).await? {
            return Ok(decision);
        }

        // 获取回调函数
        let callback = {
            let cb = self.callback.read().await;
            cb.clone()
        };

        let callback = match callback {
            Some(cb) => cb,
            None => {
                // 未配置回调，自动拒绝（返回 Denied 而非 Err，
                // 使无 callback 的默认 Guardian 仍可被调用并安全降级为拒绝）。
                {
                    let mut stats = self.stats.write().await;
                    stats.auto_denied += 1;
                }
                return Ok(ApprovalDecision::Denied {
                    reason: "No approval callback configured".to_string(),
                });
            }
        };

        // 确定超时时间
        let timeout_secs = self.get_timeout(&request);
        let timeout = Duration::from_secs(timeout_secs);

        // 在超时限制下调用回调
        let result = tokio::time::timeout(timeout, async {
            // 在阻塞上下文中运行回调，因为它是同步 Fn
            // 在实际实现中，这里会接入真正的用户界面
            tokio::task::spawn_blocking({
                let request = request.clone();
                let callback = callback.clone();
                move || callback(request)
            })
            .await
        })
        .await;

        match result {
            Ok(Ok(decision)) => {
                // 更新统计信息
                let mut stats = self.stats.write().await;
                match &decision {
                    ApprovalDecision::Approved => stats.approved += 1,
                    ApprovalDecision::Denied { .. } => stats.denied += 1,
                    ApprovalDecision::Timeout => stats.timeouts += 1,
                }
                Ok(decision)
            }
            Ok(Err(e)) => Err(GuardianError::RequestFailed(format!(
                "Callback error: {}",
                e
            ))),
            Err(_) => {
                // 超时
                let mut stats = self.stats.write().await;
                stats.timeouts += 1;
                Ok(ApprovalDecision::Timeout)
            }
        }
    }

    /// 纯策略评估：返回 [`GuardianVerdict`]，不更新统计、不调用回调。
    ///
    /// 与 [`Guardian::request_approval`] 使用同一套规则（按类型覆盖 → 风险阈值），
    /// 但 `SandboxOverride` 永远不会得到 `AutoApprove`。
    pub fn evaluate(&self, request: &GuardianApprovalRequest) -> GuardianVerdict {
        let risk_level = request.operation_type.default_risk_level();
        let never_approve = request.operation_type.never_auto_approve();
        let type_key = type_key_of(&request.operation_type);

        if let Some(type_policy) = self.policy.per_type_policy.get(&type_key) {
            if type_policy.auto_approve && !never_approve {
                return GuardianVerdict::AutoApprove;
            }
            if type_policy.auto_deny {
                return GuardianVerdict::AutoDeny {
                    reason: "Auto-denied by policy".to_string(),
                };
            }
        }
        if risk_level < self.policy.auto_approve_below_risk && !never_approve {
            return GuardianVerdict::AutoApprove;
        }
        if risk_level >= self.policy.auto_deny_above_risk {
            return GuardianVerdict::AutoDeny {
                reason: format!(
                    "Risk level {} exceeds threshold {}",
                    risk_level, self.policy.auto_deny_above_risk
                ),
            };
        }
        GuardianVerdict::Ask
    }

    /// 检查策略以自动批准/拒绝。
    async fn check_policy(
        &self,
        request: &GuardianApprovalRequest,
    ) -> Result<Option<ApprovalDecision>, GuardianError> {
        let risk_level = request.operation_type.default_risk_level();
        let never_approve = request.operation_type.never_auto_approve();

        // 首先检查按类型的策略
        let type_key = type_key_of(&request.operation_type);

        if let Some(type_policy) = self.policy.per_type_policy.get(&type_key) {
            if type_policy.auto_approve && !never_approve {
                let mut stats = self.stats.write().await;
                stats.auto_approved += 1;
                stats.approved += 1;
                return Ok(Some(ApprovalDecision::Approved));
            }
            if type_policy.auto_deny {
                let mut stats = self.stats.write().await;
                stats.auto_denied += 1;
                stats.denied += 1;
                return Ok(Some(ApprovalDecision::Denied {
                    reason: "Auto-denied by policy".to_string(),
                }));
            }
        }

        // 检查风险级别阈值
        if risk_level < self.policy.auto_approve_below_risk && !never_approve {
            let mut stats = self.stats.write().await;
            stats.auto_approved += 1;
            stats.approved += 1;
            return Ok(Some(ApprovalDecision::Approved));
        }

        if risk_level >= self.policy.auto_deny_above_risk {
            let mut stats = self.stats.write().await;
            stats.auto_denied += 1;
            stats.denied += 1;
            return Ok(Some(ApprovalDecision::Denied {
                reason: format!(
                    "Risk level {} exceeds threshold {}",
                    risk_level, self.policy.auto_deny_above_risk
                ),
            }));
        }

        Ok(None)
    }

    /// 获取请求的超时时间。
    fn get_timeout(&self, request: &GuardianApprovalRequest) -> u64 {
        let type_key = type_key_of(&request.operation_type);

        self.policy
            .per_type_policy
            .get(&type_key)
            .and_then(|p| p.timeout_secs)
            .unwrap_or(self.policy.default_timeout_secs)
    }

    /// 获取当前统计信息。
    pub async fn get_stats(&self) -> GuardianStats {
        self.stats.read().await.clone()
    }

    /// 重置统计信息。
    pub async fn reset_stats(&self) {
        let mut stats = self.stats.write().await;
        *stats = GuardianStats::default();
    }
}

/// 策略表使用的类型键（serde camelCase 名称，小写）。
fn type_key_of(operation_type: &ApprovalType) -> String {
    serde_json::to_string(operation_type)
        .unwrap_or_default()
        .trim_matches('"')
        .to_lowercase()
}

/// Shell 审批请求构建器。
#[derive(Debug, Clone)]
pub struct ShellApprovalBuilder {
    command: String,
    cwd: PathBuf,
    justification: String,
}

impl ShellApprovalBuilder {
    /// 创建新的 Shell 审批构建器。
    pub fn new(command: impl Into<String>) -> Self {
        Self {
            command: command.into(),
            cwd: std::env::current_dir().unwrap_or_default(),
            justification: String::new(),
        }
    }

    /// 设置工作目录。
    pub fn cwd(mut self, path: impl Into<PathBuf>) -> Self {
        self.cwd = path.into();
        self
    }

    /// 设置审批理由。
    pub fn justify(mut self, reason: impl Into<String>) -> Self {
        self.justification = reason.into();
        self
    }

    /// 构建审批请求。
    pub fn build(self) -> GuardianApprovalRequest {
        GuardianApprovalRequest {
            id: format!("shell-{}", uuid::Uuid::new_v4()),
            operation_type: ApprovalType::Shell,
            cwd: self.cwd,
            permissions: vec!["shell.execute".to_string()],
            justification: self.justification,
            context: serde_json::json!({
                "command": self.command,
            }),
            timestamp: chrono::Utc::now().to_rfc3339(),
        }
    }
}

/// 补丁审批请求构建器。
#[derive(Debug, Clone)]
pub struct PatchApprovalBuilder {
    file_path: PathBuf,
    patch_type: String,
    cwd: PathBuf,
    justification: String,
}

impl PatchApprovalBuilder {
    /// 创建新的补丁审批构建器。
    pub fn new(file_path: impl Into<PathBuf>, patch_type: impl Into<String>) -> Self {
        Self {
            file_path: file_path.into(),
            patch_type: patch_type.into(),
            cwd: std::env::current_dir().unwrap_or_default(),
            justification: String::new(),
        }
    }

    /// 设置工作目录。
    pub fn cwd(mut self, path: impl Into<PathBuf>) -> Self {
        self.cwd = path.into();
        self
    }

    /// 设置审批理由。
    pub fn justify(mut self, reason: impl Into<String>) -> Self {
        self.justification = reason.into();
        self
    }

    /// 构建审批请求。
    pub fn build(self) -> GuardianApprovalRequest {
        GuardianApprovalRequest {
            id: format!("patch-{}", uuid::Uuid::new_v4()),
            operation_type: ApprovalType::ApplyPatch,
            cwd: self.cwd,
            permissions: vec!["fs.write".to_string()],
            justification: self.justification,
            context: serde_json::json!({
                "filePath": self.file_path,
                "patchType": self.patch_type,
            }),
            timestamp: chrono::Utc::now().to_rfc3339(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_approval_type_labels() {
        assert_eq!(ApprovalType::Shell.label(), "Shell Command");
        assert_eq!(ApprovalType::ApplyPatch.label(), "Apply Patch");
    }

    #[test]
    fn test_approval_type_risk_levels() {
        assert_eq!(ApprovalType::Execve.default_risk_level(), 5);
        assert_eq!(ApprovalType::NetworkAccess.default_risk_level(), 2);
    }

    #[test]
    fn sandbox_override_is_never_auto_approved_even_with_type_policy() {
        let mut per_type = HashMap::new();
        per_type.insert(
            "sandboxoverride".to_string(),
            TypePolicy {
                auto_approve: true,
                auto_deny: false,
                timeout_secs: None,
            },
        );
        // Permissive policy: low threshold would approve, type policy says approve.
        let guardian = Guardian::new(GuardianPolicy {
            auto_approve_below_risk: 10,
            auto_deny_above_risk: 10,
            per_type_policy: per_type,
            ..Default::default()
        });
        let request = GuardianApprovalRequest {
            id: "sb".to_string(),
            operation_type: ApprovalType::SandboxOverride,
            cwd: PathBuf::from("/tmp"),
            permissions: vec![],
            justification: String::new(),
            context: serde_json::json!({}),
            timestamp: chrono::Utc::now().to_rfc3339(),
        };
        assert_ne!(guardian.evaluate(&request), GuardianVerdict::AutoApprove);
        assert_eq!(ApprovalType::SandboxOverride.default_risk_level(), 5);
    }

    #[test]
    fn evaluate_matches_threshold_rules_for_normal_types() {
        let guardian = Guardian::with_defaults();
        let make = |t: ApprovalType| GuardianApprovalRequest {
            id: "e".to_string(),
            operation_type: t,
            cwd: PathBuf::from("/tmp"),
            permissions: vec![],
            justification: String::new(),
            context: serde_json::json!({}),
            timestamp: chrono::Utc::now().to_rfc3339(),
        };
        assert_eq!(
            guardian.evaluate(&make(ApprovalType::NetworkAccess)),
            GuardianVerdict::Ask
        );
        assert!(matches!(
            guardian.evaluate(&make(ApprovalType::Execve)),
            GuardianVerdict::AutoDeny { .. }
        ));
    }

    #[test]
    fn test_default_policy() {
        let policy = GuardianPolicy::default();
        assert_eq!(policy.default_timeout_secs, 90);
        assert_eq!(policy.auto_approve_below_risk, 2);
        assert_eq!(policy.auto_deny_above_risk, 5);
    }

    #[test]
    fn test_shell_approval_builder() {
        let request = ShellApprovalBuilder::new("ls -la")
            .cwd("/tmp")
            .justify("List files")
            .build();

        assert_eq!(request.operation_type, ApprovalType::Shell);
        assert!(request.context["command"].as_str().unwrap().contains("ls"));
    }

    #[test]
    fn test_patch_approval_builder() {
        let request = PatchApprovalBuilder::new("/src/main.rs", "replace")
            .justify("Fix bug")
            .build();

        assert_eq!(request.operation_type, ApprovalType::ApplyPatch);
        assert!(request.permissions.contains(&"fs.write".to_string()));
    }

    #[tokio::test]
    async fn test_guardian_auto_approve_low_risk() {
        let policy = GuardianPolicy {
            auto_approve_below_risk: 3,
            ..Default::default()
        };
        let guardian = Guardian::new(policy);

        // NetworkAccess 风险级别为 2，应自动批准
        let request = GuardianApprovalRequest {
            id: "test-1".to_string(),
            operation_type: ApprovalType::NetworkAccess,
            cwd: PathBuf::from("/tmp"),
            permissions: vec!["network.http".to_string()],
            justification: "Fetch data".to_string(),
            context: serde_json::json!({}),
            timestamp: chrono::Utc::now().to_rfc3339(),
        };

        let decision = guardian.request_approval(request).await.unwrap();
        assert_eq!(decision, ApprovalDecision::Approved);

        let stats = guardian.get_stats().await;
        assert_eq!(stats.auto_approved, 1);
    }

    #[tokio::test]
    async fn test_guardian_auto_deny_high_risk() {
        let policy = GuardianPolicy {
            auto_deny_above_risk: 4,
            ..Default::default()
        };
        let guardian = Guardian::new(policy);

        // Execve 风险级别为 5，应自动拒绝
        let request = GuardianApprovalRequest {
            id: "test-2".to_string(),
            operation_type: ApprovalType::Execve,
            cwd: PathBuf::from("/tmp"),
            permissions: vec!["process.execve".to_string()],
            justification: "Replace process".to_string(),
            context: serde_json::json!({}),
            timestamp: chrono::Utc::now().to_rfc3339(),
        };

        let decision = guardian.request_approval(request).await.unwrap();
        assert!(matches!(decision, ApprovalDecision::Denied { .. }));

        let stats = guardian.get_stats().await;
        assert_eq!(stats.auto_denied, 1);
    }

    #[tokio::test]
    async fn test_guardian_stats_tracking() {
        let guardian = Guardian::with_defaults();
        guardian.reset_stats().await;

        let stats = guardian.get_stats().await;
        assert_eq!(stats.total_requests, 0);

        // 发出自动批准的请求
        let request = GuardianApprovalRequest {
            id: "test-3".to_string(),
            operation_type: ApprovalType::NetworkAccess,
            cwd: PathBuf::from("/tmp"),
            permissions: vec![],
            justification: "Test".to_string(),
            context: serde_json::json!({}),
            timestamp: chrono::Utc::now().to_rfc3339(),
        };

        guardian.request_approval(request).await.unwrap();

        let stats = guardian.get_stats().await;
        assert_eq!(stats.total_requests, 1);
    }
}
