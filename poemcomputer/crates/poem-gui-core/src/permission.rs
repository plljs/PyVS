//! 共享 CLI/TUI 运行时的 GUI 权限适配器。
//!
//! 本模块故意不执行工具，也不决定工具是否安全。运行时权限策略属于
//! `poem-cli`；GUI 仅暴露共享工具名称并为 UI 提示提供回调形式。

use poem_tools::ToolRegistry;
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionDecision {
    AllowOnce,
    AllowSession,
    AllowPoemSession,
    AllowGlobalPoemSession,
    ApplySuggestions,
    AllowAlways,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionResolution {
    pub decision: PermissionDecision,
    pub message: Option<String>,
}

impl PermissionResolution {
    pub fn new(decision: PermissionDecision) -> Self {
        Self {
            decision,
            message: None,
        }
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        let message = message.into();
        self.message = (!message.trim().is_empty()).then_some(message);
        self
    }
}

impl From<PermissionDecision> for PermissionResolution {
    fn from(decision: PermissionDecision) -> Self {
        Self::new(decision)
    }
}

impl PermissionDecision {
    pub fn from_label(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "allow" => Self::AllowOnce,
            "allow_session" => Self::AllowSession,
            "allow_poem_session" => Self::AllowPoemSession,
            "allow_global_poem_session" => Self::AllowGlobalPoemSession,
            "apply_suggestions" => Self::ApplySuggestions,
            "always_allow" | "allow_always" => Self::AllowAlways,
            _ => Self::Deny,
        }
    }

    pub fn allows(self) -> bool {
        matches!(
            self,
            Self::AllowOnce
                | Self::AllowSession
                | Self::AllowPoemSession
                | Self::AllowGlobalPoemSession
                | Self::ApplySuggestions
                | Self::AllowAlways
        )
    }

    pub fn persists(self) -> bool {
        matches!(self, Self::AllowAlways)
    }

    pub fn applies_session_updates(self) -> bool {
        matches!(
            self,
            Self::AllowSession
                | Self::AllowPoemSession
                | Self::AllowGlobalPoemSession
                | Self::ApplySuggestions
        )
    }
}

/// 权限询问回调类型。返回结构化决策以对齐 TUI 的本次允许/始终允许/拒绝语义。
///
/// 参数顺序：tool_use_id、tool_name、input、permission_updates_json、worker_name。
/// tool_use_id 是工具调用块的真实 ID（如 call_01_xxx），用于与 real_loop 发出的
/// PermissionRequested 事件对齐，避免前端用错误 ID 查询 pending 请求。
pub type PermissionDecisionCallback = Arc<
    dyn Fn(&str, &str, &serde_json::Value, Option<&str>, Option<&str>) -> PermissionResolution
        + Send
        + Sync,
>;

pub fn available_core_permission_tool_names(
    working_directory: PathBuf,
) -> Result<Vec<String>, String> {
    let tool_results_root =
        poem_config::cache_migration::workspace_state_directory(&working_directory)
            .join("tool-results");
    let registry = ToolRegistry::with_workspace_tools_and_session_roots(
        working_directory,
        None,
        tool_results_root,
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    )
    .map_err(|error| format!("Failed to create shared tool registry: {error}"))?;
    Ok(registry
        .tool_names()
        .into_iter()
        .map(str::to_string)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_decision_labels_preserve_tui_allow_once_always_and_deny() {
        assert_eq!(
            PermissionDecision::from_label("allow"),
            PermissionDecision::AllowOnce
        );
        assert_eq!(
            PermissionDecision::from_label("always_allow"),
            PermissionDecision::AllowAlways
        );
        assert_eq!(
            PermissionDecision::from_label("allow_session"),
            PermissionDecision::AllowSession
        );
        assert_eq!(
            PermissionDecision::from_label("apply_suggestions"),
            PermissionDecision::ApplySuggestions
        );
        assert_eq!(
            PermissionDecision::from_label("allow_always"),
            PermissionDecision::AllowAlways
        );
        assert_eq!(
            PermissionDecision::from_label("deny"),
            PermissionDecision::Deny
        );
        assert_eq!(
            PermissionDecision::from_label("unexpected"),
            PermissionDecision::Deny
        );

        assert!(PermissionDecision::AllowOnce.allows());
        assert!(!PermissionDecision::AllowOnce.persists());
        assert!(PermissionDecision::AllowSession.allows());
        assert!(PermissionDecision::AllowSession.applies_session_updates());
        assert!(PermissionDecision::ApplySuggestions.allows());
        assert!(PermissionDecision::ApplySuggestions.applies_session_updates());
        assert!(PermissionDecision::AllowAlways.allows());
        assert!(PermissionDecision::AllowAlways.persists());
        assert!(!PermissionDecision::Deny.allows());
        assert!(!PermissionDecision::Deny.persists());
    }
}
