//! 钩子类型定义。
//!
//! 本模块定义钩子系统的核心类型，对齐 TS `hooks/hookEvents.ts` 和 `hooks/hooksConfigManager.ts`。

use serde::{Deserialize, Serialize};

/// 钩子事件类型。
///
/// 对齐 TS `HookEvent` 枚举，覆盖所有 26 种事件类型。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HookEventType {
    /// 工具执行前。
    PreToolUse,
    /// 工具执行后。
    PostToolUse,
    /// 工具执行失败后。
    PostToolUseFailure,
    /// 权限被拒绝。
    PermissionDenied,
    /// 通知事件。
    Notification,
    /// 用户提交提示。
    UserPromptSubmit,
    /// 会话开始。
    SessionStart,
    /// 停止事件。
    Stop,
    /// 停止失败。
    StopFailure,
    /// 子代理开始。
    SubagentStart,
    /// 子代理停止。
    SubagentStop,
    /// 压缩前。
    PreCompact,
    /// 压缩后。
    PostCompact,
    /// 会话结束。
    SessionEnd,
    /// 权限请求。
    PermissionRequest,
    /// 设置事件。
    Setup,
    /// 会话开始前（旧版）。
    PreSession,
    /// 会话结束后（旧版）。
    PostSession,
    /// 消息发送前（旧版）。
    PreMessage,
    /// 消息发送后（旧版）。
    PostMessage,
    /// 自定义事件。
    Custom(String),
}

impl HookEventType {
    /// 返回事件类型的字符串表示。
    pub fn as_str(&self) -> String {
        match self {
            Self::PreToolUse => "PreToolUse".to_string(),
            Self::PostToolUse => "PostToolUse".to_string(),
            Self::PostToolUseFailure => "PostToolUseFailure".to_string(),
            Self::PermissionDenied => "PermissionDenied".to_string(),
            Self::Notification => "Notification".to_string(),
            Self::UserPromptSubmit => "UserPromptSubmit".to_string(),
            Self::SessionStart => "SessionStart".to_string(),
            Self::Stop => "Stop".to_string(),
            Self::StopFailure => "StopFailure".to_string(),
            Self::SubagentStart => "SubagentStart".to_string(),
            Self::SubagentStop => "SubagentStop".to_string(),
            Self::PreCompact => "PreCompact".to_string(),
            Self::PostCompact => "PostCompact".to_string(),
            Self::SessionEnd => "SessionEnd".to_string(),
            Self::PermissionRequest => "PermissionRequest".to_string(),
            Self::Setup => "Setup".to_string(),
            Self::PreSession => "PreSession".to_string(),
            Self::PostSession => "PostSession".to_string(),
            Self::PreMessage => "PreMessage".to_string(),
            Self::PostMessage => "PostMessage".to_string(),
            Self::Custom(name) => name.clone(),
        }
    }

    /// 判断是否为工具相关事件。
    pub fn is_tool_event(&self) -> bool {
        matches!(
            self,
            Self::PreToolUse | Self::PostToolUse | Self::PostToolUseFailure
        )
    }
}

/// 钩子执行类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookExecType {
    /// 命令执行。
    Command,
    /// HTTP 请求。
    Http,
    /// Agent 执行。
    Agent,
    /// 提示执行。
    Prompt,
}

/// 钩子执行结果。
///
/// 对齐 TS `HookResult`，表示钩子执行的最终结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HookOutcome {
    /// 钩子执行成功，允许继续。
    Success,
    /// 钩子阻止了操作。
    Blocking {
        /// 阻止原因。
        error: String,
    },
    /// 钩子执行出错但不阻止。
    NonBlockingError {
        /// 错误输出。
        stderr: String,
    },
    /// 钩子执行被取消。
    Cancelled,
}

/// 钩子权限行为。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HookPermissionBehavior {
    /// 允许工具继续执行。
    Allow,
    /// 拒绝工具执行。
    Deny,
    /// 进入正常询问流程。
    Ask,
    /// 不改变权限流程，仅透传其它输出。
    Passthrough,
}

/// 钩子配置。
///
/// 对齐 TS `HookCommand` 和 `HookConfig`。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookConfig {
    /// 钩子名称。
    pub name: String,
    /// 事件类型。
    pub event_type: HookEventType,
    /// 执行类型。
    pub exec_type: HookExecType,
    /// 执行命令或 URL。
    pub exec_target: String,
    /// 超时时间（秒）。
    pub timeout_secs: u64,
    /// 是否启用。
    pub enabled: bool,
    /// 工具名称匹配模式（glob）。
    ///
    /// 当设置时，只有匹配该模式的工具才会触发此钩子。
    /// 支持 `*` 通配符和 `mcp__server__*` 前缀匹配。
    pub tool_pattern: Option<String>,
    /// 技能根目录（用于技能范围钩子）。
    pub skill_root: Option<String>,
}

impl HookConfig {
    /// 判断此钩子是否匹配给定的工具名称。
    pub fn matches_tool(&self, tool_name: &str) -> bool {
        match &self.tool_pattern {
            Some(pattern) => crate::matcher::matches_tool_pattern(pattern, tool_name),
            None => true, // 无模式则匹配所有工具
        }
    }
}

/// 钩子事件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookEvent {
    /// 事件类型。
    pub event_type: HookEventType,
    /// 工具名称（如果是工具相关事件）。
    pub tool_name: Option<String>,
    /// 输入数据。
    pub input: serde_json::Value,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

/// 钩子结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HookResult {
    /// 是否允许继续。
    pub allow: bool,
    /// 消息。
    pub message: Option<String>,
    /// 修改后的输入。
    pub modified_input: Option<serde_json::Value>,
    /// 输出数据。
    pub output: Option<serde_json::Value>,
    /// 是否阻止主流程继续。
    pub prevent_continuation: bool,
    /// 停止原因。
    pub stop_reason: Option<String>,
    /// 权限行为。
    pub permission_behavior: Option<HookPermissionBehavior>,
    /// 权限决策原因。
    pub permission_decision_reason: Option<String>,
    /// 附加上下文。
    pub additional_contexts: Vec<String>,
    /// MCP 工具输出更新。
    pub updated_mcp_tool_output: Option<serde_json::Value>,
}

impl HookResult {
    /// 创建允许结果。
    pub fn allow() -> Self {
        Self {
            allow: true,
            message: None,
            modified_input: None,
            output: None,
            prevent_continuation: false,
            stop_reason: None,
            permission_behavior: None,
            permission_decision_reason: None,
            additional_contexts: Vec::new(),
            updated_mcp_tool_output: None,
        }
    }

    /// 创建阻止结果。
    pub fn block(message: impl Into<String>) -> Self {
        Self {
            allow: false,
            message: Some(message.into()),
            modified_input: None,
            output: None,
            prevent_continuation: false,
            stop_reason: None,
            permission_behavior: None,
            permission_decision_reason: None,
            additional_contexts: Vec::new(),
            updated_mcp_tool_output: None,
        }
    }

    /// 从结果获取 HookOutcome。
    pub fn outcome(&self) -> HookOutcome {
        if self.allow {
            HookOutcome::Success
        } else {
            HookOutcome::Blocking {
                error: self.message.clone().unwrap_or_default(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_event_type_as_str() {
        assert_eq!(HookEventType::PreToolUse.as_str(), "PreToolUse");
        assert_eq!(HookEventType::Stop.as_str(), "Stop");
        assert_eq!(HookEventType::SubagentStop.as_str(), "SubagentStop");
        assert_eq!(HookEventType::Notification.as_str(), "Notification");
        assert_eq!(
            HookEventType::Custom("my_event".to_string()).as_str(),
            "my_event"
        );
    }

    #[test]
    fn hook_event_type_is_tool_event() {
        assert!(HookEventType::PreToolUse.is_tool_event());
        assert!(HookEventType::PostToolUse.is_tool_event());
        assert!(HookEventType::PostToolUseFailure.is_tool_event());
        assert!(!HookEventType::Stop.is_tool_event());
        assert!(!HookEventType::Notification.is_tool_event());
    }

    #[test]
    fn hook_config_matches_tool_no_pattern() {
        let config = HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: None,
            skill_root: None,
        };
        assert!(config.matches_tool("Bash"));
        assert!(config.matches_tool("Read"));
    }

    #[test]
    fn hook_config_matches_tool_with_pattern() {
        let config = HookConfig {
            name: "test".to_string(),
            event_type: HookEventType::PreToolUse,
            exec_type: HookExecType::Command,
            exec_target: "echo".to_string(),
            timeout_secs: 30,
            enabled: true,
            tool_pattern: Some("Bash".to_string()),
            skill_root: None,
        };
        assert!(config.matches_tool("Bash"));
        assert!(!config.matches_tool("Read"));
    }

    #[test]
    fn hook_result_allow() {
        let result = HookResult::allow();
        assert!(result.allow);
        assert!(result.message.is_none());
        assert!(matches!(result.outcome(), HookOutcome::Success));
    }

    #[test]
    fn hook_result_block() {
        let result = HookResult::block("denied");
        assert!(!result.allow);
        assert_eq!(result.message.as_deref(), Some("denied"));
        assert!(matches!(result.outcome(), HookOutcome::Blocking { .. }));
    }
}
