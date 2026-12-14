//! PoemAI 协议权限类型定义模块。
//!
//! 本模块定义权限系统相关的类型，包括权限行为、权限模式、权限请求和响应等。
//!
//! 文件名称：permission.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::ids::{SessionId, ToolUseId};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Built-in operations whose public contract only reads state. Unknown tools,
/// skills, task control and MCP tool calls require their own runtime policy.
pub const READ_ONLY_TOOL_NAMES: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "ListFiles",
    "WebFetch",
    "WebSearch",
    "TaskOutput",
    "LSP",
    "ListMcpResourcesTool",
    "ListMcpResources",
    "ReadMcpResourceTool",
    "ReadMcpResource",
    "CurrentTime",
    "SearchSkills",
    "SearchPlugins",
    "ListConnectors",
    "ListAgents",
    "WaitAgent",
    "WaitAgentMessage",
    "ReadAgentEvents",
    "ReadAgentConversation",
    "ListAgentChannels",
    "ReadAgentChannel",
    "PromptReference",
    "ToolSearch",
];
pub const EDIT_TOOL_NAMES: &[&str] = &["Write", "Edit", "MultiEdit", "NotebookEdit"];

pub fn is_read_only_tool_name(name: &str) -> bool {
    READ_ONLY_TOOL_NAMES.contains(&name)
}

pub fn is_edit_tool_name(name: &str) -> bool {
    EDIT_TOOL_NAMES.contains(&name)
}

/// One spelling/alias table for configuration and runtime permission modes.
/// `bubble` is internal; configuration admission can exclude it explicitly.
pub fn canonical_permission_mode(value: &str) -> Option<&'static str> {
    match value.trim().to_ascii_lowercase().as_str() {
        "default" => Some("default"),
        "plan" => Some("plan"),
        "acceptedits" => Some("acceptEdits"),
        "bypasspermissions" | "bypass" | "yolo" | "allow" | "allowall" | "allow-all" => {
            Some("bypassPermissions")
        }
        "dontask" | "deny" | "denyall" | "deny-all" => Some("dontAsk"),
        "askpermission" | "ask" => Some("askPermission"),
        "auto" => Some("auto"),
        "bubble" => Some("bubble"),
        _ => None,
    }
}

/// Coarse query admission does not grant auto/plan/edit modes blanket access.
/// Their tool-specific policy must still be evaluated by the permission engine.
pub fn permission_behavior_for_mode(value: &str) -> Option<PermissionBehavior> {
    canonical_permission_mode(value).map(|mode| match mode {
        "bypassPermissions" => PermissionBehavior::Allow,
        "dontAsk" => PermissionBehavior::Deny,
        _ => PermissionBehavior::Ask,
    })
}

/// 权限行为。
///
/// 该枚举对应旧实现权限系统中的 allow、deny、ask 三类稳定决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionBehavior {
    /// 允许执行。
    Allow,
    /// 拒绝执行。
    Deny,
    /// 请求 UI 或上层调用方询问用户。
    Ask,
}

impl PermissionBehavior {
    /// 返回协议中的权限行为字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionBehavior::Allow => "allow",
            PermissionBehavior::Deny => "deny",
            PermissionBehavior::Ask => "ask",
        }
    }

    /// 从字符串解析权限行为。
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match s {
            "allow" => Some(PermissionBehavior::Allow),
            "deny" => Some(PermissionBehavior::Deny),
            "ask" => Some(PermissionBehavior::Ask),
            _ => None,
        }
    }
}

/// 权限模式。
///
/// 对应 TS 的 PermissionMode 类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionMode {
    /// 默认模式（需要确认）。
    Default,
    /// 计划模式（只读）。
    Plan,
    /// 绕过权限模式（自动允许）。
    BypassPermissions,
    /// 自动模式（智能判断）。
    Auto,
}

impl PermissionMode {
    /// 返回模式字符串。
    pub fn as_str(&self) -> &'static str {
        match self {
            PermissionMode::Default => "default",
            PermissionMode::Plan => "plan",
            PermissionMode::BypassPermissions => "bypassPermissions",
            PermissionMode::Auto => "auto",
        }
    }

    /// 从字符串解析权限模式。
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Option<Self> {
        match canonical_permission_mode(s)? {
            "default" => Some(PermissionMode::Default),
            "plan" => Some(PermissionMode::Plan),
            "bypassPermissions" => Some(PermissionMode::BypassPermissions),
            "auto" => Some(PermissionMode::Auto),
            _ => None,
        }
    }

    /// 判断是否为只读模式。
    pub fn is_read_only(&self) -> bool {
        matches!(self, PermissionMode::Plan)
    }

    /// 判断是否自动允许。
    pub fn is_auto_allow(&self) -> bool {
        matches!(self, PermissionMode::BypassPermissions)
    }
}

/// 权限规则来源。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RuleSource {
    /// 用户配置。
    User,
    /// 项目配置。
    Project,
    /// 策略配置。
    Policy,
    /// 命令行参数。
    CommandLine,
}

/// 按来源分组的工具权限规则。
pub type ToolPermissionRulesBySource = HashMap<RuleSource, Vec<ToolPermissionRule>>;

/// 工具权限规则。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPermissionRule {
    /// 工具名称（支持通配符）。
    pub tool_pattern: String,
    /// 可选的内容模式。
    pub content_pattern: Option<String>,
    /// 权限行为。
    pub behavior: PermissionBehavior,
}

impl ToolPermissionRule {
    /// 创建工具权限规则。
    pub fn new(tool_pattern: impl Into<String>, behavior: PermissionBehavior) -> Self {
        Self {
            tool_pattern: tool_pattern.into(),
            content_pattern: None,
            behavior,
        }
    }

    /// 设置内容模式。
    pub fn with_content_pattern(mut self, pattern: impl Into<String>) -> Self {
        self.content_pattern = Some(pattern.into());
        self
    }
}

/// 权限请求协议对象。
///
/// 该结构用于 Rust core 向 UI 或旧 Node 层请求权限决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRequest {
    /// 当前会话 ID。
    pub session_id: SessionId,
    /// 待授权的工具调用 ID。
    pub tool_use_id: ToolUseId,
    /// 工具名称。
    pub tool_name: String,
    /// 面向用户或测试的风险说明。
    pub reason: String,
    /// 原始工具输入 JSON。UI 可据此生成旧版兼容的细粒度权限规则。
    pub tool_input_json: Option<String>,
    /// 旧版 `PermissionUpdate[]` suggestions 的 JSON 文本。
    ///
    /// 协议层只保存原始 JSON，不依赖权限规则实现 crate；TUI 或上层调用方负责按旧 schema 解析。
    pub permission_updates_json: Option<String>,
    /// 可选 worker 名称；主线程请求为空，子 Agent 请求用于父 UI 标识来源。
    pub worker_name: Option<String>,
}

impl PermissionRequest {
    /// 构造权限请求。
    ///
    /// `session_id` 是当前会话；`tool_use_id` 是工具调用 ID；`tool_name` 是工具名；
    /// `reason` 是风险说明。
    /// 返回值只保存协议字段，不弹 UI、不执行工具、不写审计日志。
    /// 当前函数不失败；字段非空校验由更外层工具 schema 和 ID 类型负责。
    pub fn new(
        session_id: SessionId,
        tool_use_id: ToolUseId,
        tool_name: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            session_id,
            tool_use_id,
            tool_name: tool_name.into(),
            reason: reason.into(),
            tool_input_json: None,
            permission_updates_json: None,
            worker_name: None,
        }
    }

    /// 附加原始工具输入 JSON。
    pub fn with_tool_input_json(mut self, input_json: impl Into<String>) -> Self {
        self.tool_input_json = Some(input_json.into());
        self
    }

    /// 附加旧版 `PermissionUpdate[]` suggestions JSON。
    pub fn with_permission_updates_json(mut self, updates_json: impl Into<String>) -> Self {
        self.permission_updates_json = Some(updates_json.into());
        self
    }

    /// 设置发起请求的 worker 名称。
    pub fn with_worker_name(mut self, worker_name: impl Into<String>) -> Self {
        self.worker_name = Some(worker_name.into());
        self
    }
}

/// 权限响应协议对象。
///
/// 该结构保存 UI 或调用方对权限请求的最终决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionResponse {
    /// 对应的工具调用 ID。
    pub tool_use_id: ToolUseId,
    /// 权限行为。
    pub behavior: PermissionBehavior,
    /// 可选说明；拒绝时通常包含原因。
    pub message: Option<String>,
    /// 权限 UI 或上层确认后更新的工具输入 JSON。
    ///
    /// 旧版 IDE diff 允许用户在 IDE 中保存修改后的内容；允许响应必须把该内容
    /// 回传给 core，core 才能用更新后的输入执行工具。
    pub updated_input_json: Option<String>,
}

impl PermissionResponse {
    /// 构造权限响应。
    ///
    /// `tool_use_id` 是对应工具调用；`behavior` 是 allow/deny/ask 决策；
    /// `message` 是可选说明。
    /// 返回值不执行工具、不修改权限配置，也不写文件。
    pub fn new(
        tool_use_id: ToolUseId,
        behavior: PermissionBehavior,
        message: Option<String>,
    ) -> Self {
        Self {
            tool_use_id,
            behavior,
            message,
            updated_input_json: None,
        }
    }

    /// 附加确认后更新的工具输入 JSON。
    pub fn with_updated_input_json(mut self, updated_input_json: impl Into<String>) -> Self {
        self.updated_input_json = Some(updated_input_json.into());
        self
    }
}

/// 沙箱权限请求协议对象。
///
/// 旧 REPL 中网络沙箱权限独立于普通工具权限队列，按 host 聚合响应。
/// 该结构保留最小稳定字段，供 Rust core、TUI 和 golden fixture 共享。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPermissionRequest {
    /// 请求 ID。
    pub request_id: String,
    /// 请求访问的 host。
    pub host: String,
    /// 可选文件系统目标路径。设置后该请求表示文件权限，而非网络 host。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 文件访问操作（read/write/read_write/execute）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    /// 发起请求的工具名称。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// 面向用户的请求原因。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// 可选 worker 名称；主线程本地请求为空。
    pub worker_name: Option<String>,
}

impl SandboxPermissionRequest {
    /// 构造沙箱权限请求。
    pub fn new(request_id: impl Into<String>, host: impl Into<String>) -> Self {
        Self {
            request_id: request_id.into(),
            host: host.into(),
            path: None,
            operation: None,
            tool_name: None,
            reason: None,
            worker_name: None,
        }
    }

    /// 构造文件系统路径权限请求。
    pub fn for_path(
        request_id: impl Into<String>,
        tool_name: impl Into<String>,
        path: impl Into<String>,
        operation: impl Into<String>,
    ) -> Self {
        let path = path.into();
        let tool_name = tool_name.into();
        Self {
            request_id: request_id.into(),
            host: path.clone(),
            path: Some(path.clone()),
            operation: Some(operation.into()),
            reason: Some(format!("{tool_name} 申请访问路径 {path}")),
            tool_name: Some(tool_name),
            worker_name: None,
        }
    }

    /// 判断请求是否为文件系统路径请求。
    pub fn is_path_request(&self) -> bool {
        self.path.is_some()
    }

    /// 设置 worker 名称。
    pub fn with_worker_name(mut self, worker_name: impl Into<String>) -> Self {
        self.worker_name = Some(worker_name.into());
        self
    }
}

/// 沙箱权限响应协议对象。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPermissionResponse {
    /// 对应请求 ID。
    pub request_id: String,
    /// 对应 host。
    pub host: String,
    /// 对应的文件系统路径（路径请求时存在）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// 是否允许。
    pub allow: bool,
    /// 是否持久化到设置。
    pub persist_to_settings: bool,
}

impl SandboxPermissionResponse {
    /// 构造沙箱权限响应。
    pub fn new(request_id: impl Into<String>, host: impl Into<String>, allow: bool) -> Self {
        Self {
            request_id: request_id.into(),
            host: host.into(),
            path: None,
            allow,
            persist_to_settings: false,
        }
    }

    /// 从请求创建响应，保留路径目标信息。
    pub fn from_request(request: &SandboxPermissionRequest, allow: bool) -> Self {
        Self {
            request_id: request.request_id.clone(),
            host: request.host.clone(),
            path: request.path.clone(),
            allow,
            persist_to_settings: false,
        }
    }

    /// 设置是否持久化。
    pub fn with_persist_to_settings(mut self, persist: bool) -> Self {
        self.persist_to_settings = persist;
        self
    }

    /// 设置对应文件系统路径。
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// 设置可选路径目标。
    pub fn with_path_opt(mut self, path: Option<String>) -> Self {
        self.path = path;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PermissionBehavior, PermissionRequest, PermissionResponse, SandboxPermissionRequest,
        SandboxPermissionResponse,
    };
    use crate::{SessionId, ToolUseId};

    /// 校验权限行为字符串稳定。
    ///
    /// 输入是三类权限行为；返回值必须是旧协议中的稳定小写字符串。
    /// 测试无副作用。
    #[test]
    fn permission_behavior_strings_are_stable() {
        assert_eq!(PermissionBehavior::Allow.as_str(), "allow");
        assert_eq!(PermissionBehavior::Deny.as_str(), "deny");
        assert_eq!(PermissionBehavior::Ask.as_str(), "ask");
    }

    /// 校验权限请求保留会话和工具 ID。
    ///
    /// 输入是合法 ID 和工具名；返回值必须保留配对字段。
    /// 测试不弹 UI。
    #[test]
    fn permission_request_keeps_pairing_fields() {
        let session_id = SessionId::new("session-1").unwrap();
        let tool_use_id = ToolUseId::new("tool-1").unwrap();
        let request =
            PermissionRequest::new(session_id.clone(), tool_use_id.clone(), "Read", "只读");
        assert_eq!(request.session_id, session_id);
        assert_eq!(request.tool_use_id, tool_use_id);
    }

    /// 校验权限请求可携带原始工具输入 JSON。
    #[test]
    fn permission_request_keeps_tool_input_json() {
        let request = PermissionRequest::new(
            SessionId::new("session-tool-input").unwrap(),
            ToolUseId::new("tool-input").unwrap(),
            "Bash",
            "run command",
        )
        .with_tool_input_json(r#"{"command":"npm install"}"#);

        assert_eq!(
            request.tool_input_json.as_deref(),
            Some(r#"{"command":"npm install"}"#)
        );
    }

    /// 校验普通工具权限请求可携带子 Agent worker 来源。
    #[test]
    fn permission_request_keeps_worker_name() {
        let request = PermissionRequest::new(
            SessionId::new("session-worker").unwrap(),
            ToolUseId::new("tool-worker").unwrap(),
            "Bash",
            "run command",
        )
        .with_worker_name("worker-a");

        assert_eq!(request.worker_name.as_deref(), Some("worker-a"));
    }

    /// 校验权限请求可携带旧版 PermissionUpdate suggestions JSON。
    #[test]
    fn permission_request_keeps_permission_updates_json() {
        let request = PermissionRequest::new(
            SessionId::new("session-permission-updates").unwrap(),
            ToolUseId::new("tool-permission-updates").unwrap(),
            "Bash",
            "run command",
        )
        .with_permission_updates_json(
            r#"[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm:*"}],"behavior":"allow","destination":"session"}]"#,
        );

        assert_eq!(
            request.permission_updates_json.as_deref(),
            Some(
                r#"[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"npm:*"}],"behavior":"allow","destination":"session"}]"#
            )
        );
    }

    /// 校验权限响应保留行为。
    ///
    /// 输入是拒绝响应；返回值必须保留拒绝原因。
    /// 测试不修改任何权限配置。
    #[test]
    fn permission_response_keeps_decision() {
        let tool_use_id = ToolUseId::new("tool-1").unwrap();
        let response = PermissionResponse::new(
            tool_use_id,
            PermissionBehavior::Deny,
            Some("denied".to_string()),
        );
        assert_eq!(response.behavior, PermissionBehavior::Deny);
        assert_eq!(response.message.as_deref(), Some("denied"));
    }

    /// 校验权限响应可以携带确认后更新的工具输入。
    #[test]
    fn permission_response_keeps_updated_input_json() {
        let tool_use_id = ToolUseId::new("tool-updated").unwrap();
        let response = PermissionResponse::new(tool_use_id, PermissionBehavior::Allow, None)
            .with_updated_input_json(r#"{"file_path":"src/main.rs"}"#);
        assert_eq!(
            response.updated_input_json.as_deref(),
            Some(r#"{"file_path":"src/main.rs"}"#)
        );
    }

    /// 校验沙箱权限请求保留 host 和 worker 信息。
    #[test]
    fn sandbox_permission_request_keeps_host_and_worker() {
        let request =
            SandboxPermissionRequest::new("sandbox-1", "example.com").with_worker_name("worker-a");
        assert_eq!(request.request_id, "sandbox-1");
        assert_eq!(request.host, "example.com");
        assert_eq!(request.worker_name.as_deref(), Some("worker-a"));
    }

    /// 校验沙箱权限响应保留允许和持久化信息。
    #[test]
    fn sandbox_permission_response_keeps_decision() {
        let response = SandboxPermissionResponse::new("sandbox-1", "example.com", true)
            .with_persist_to_settings(true);
        assert!(response.allow);
        assert!(response.persist_to_settings);
    }

    #[test]
    fn path_sandbox_permission_roundtrips_target_metadata() {
        let request = SandboxPermissionRequest::for_path(
            "sandbox-path-1",
            "PowerShell",
            r"D:\reference-project",
            "read_write",
        );
        assert!(request.is_path_request());
        assert_eq!(request.path.as_deref(), Some(r"D:\reference-project"));
        let response = SandboxPermissionResponse::from_request(&request, true);
        assert_eq!(response.path, request.path);
        assert!(response.allow);
    }
}
