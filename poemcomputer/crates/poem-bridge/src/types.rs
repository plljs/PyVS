//! 桥接类型。

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// 工作数据类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkData {
    /// 会话工作。
    Session { id: String },
    /// 健康检查。
    Healthcheck { id: String },
}

/// 轮询返回的工作响应。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkResponse {
    /// 工作 ID。
    pub id: String,
    /// 工作类型。
    #[serde(rename = "type")]
    pub work_type: String,
    /// 环境 ID。
    pub environment_id: String,
    /// 工作状态。
    pub state: String,
    /// 工作数据。
    pub data: WorkData,
    /// 工作密钥。
    pub secret: WorkSecret,
    /// 创建时间戳。
    pub created_at: DateTime<Utc>,
}

/// 包含会话凭据的工作密钥。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkSecret {
    /// 密钥版本。
    pub version: u32,
    /// 会话入口令牌。
    pub session_ingress_token: String,
    /// API 基础 URL。
    pub api_base_url: String,
    /// 文件访问来源。
    #[serde(default)]
    pub sources: Vec<WorkSource>,
    /// 身份验证提供商。
    #[serde(default)]
    pub auth: Vec<WorkAuth>,
    /// 是否使用代码会话标志。
    #[serde(default)]
    pub use_code_sessions: bool,
}

/// 工作源配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkSource {
    /// 源名称。
    pub name: String,
    /// 源 URL。
    pub url: String,
    /// 源分支。
    pub branch: Option<String>,
}

/// 工作身份验证配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkAuth {
    /// 身份验证提供商名称。
    pub provider: String,
    /// 身份验证令牌。
    pub token: String,
}

/// 桥接会话。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BridgeSession {
    /// 会话 ID。
    pub id: String,
    /// 环境 ID。
    pub environment_id: Option<String>,
    /// 会话标题。
    pub title: Option<String>,
    /// 创建时间戳。
    pub created_at: DateTime<Utc>,
    /// 更新时间戳。
    pub updated_at: DateTime<Utc>,
    /// 会话状态。
    pub state: Option<String>,
    /// 权限模式。
    pub permission_mode: Option<String>,
    /// Git 源。
    pub git_source: Option<GitSource>,
    /// Git 结果。
    pub git_outcome: Option<GitOutcome>,
}

/// Git 源配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitSource {
    /// 仓库 URL。
    pub url: String,
    /// 分支名称。
    pub branch: Option<String>,
    /// 提交 SHA。
    pub commit_sha: Option<String>,
}

/// 会话结束后的 Git 结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitOutcome {
    /// 最终提交 SHA。
    pub commit_sha: Option<String>,
    /// 分支推送状态。
    pub pushed: Option<bool>,
}

/// v2 模式的远程凭据。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteCredentials {
    /// 工作器 JWT 令牌。
    pub worker_jwt: String,
    /// 令牌过期时间（秒）。
    pub expires_in: u64,
    /// API 基础 URL。
    pub api_base_url: String,
    /// 用于序列跟踪的工作器纪元。
    pub worker_epoch: u64,
    /// 会话 ID。
    #[serde(default)]
    pub session_id: Option<String>,
}

/// 来自服务器的控制请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlRequest {
    /// 初始化请求。
    Initialize {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
    },
    /// 设置模型请求。
    SetModel {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 模型标识符。
        model: String,
    },
    /// 设置最大思考令牌数。
    SetMaxThinkingTokens {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 最大令牌数。
        max_thinking_tokens: u32,
    },
    /// 设置权限模式。
    SetPermissionMode {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 权限模式。
        permission_mode: String,
    },
    /// 中断请求。
    Interrupt {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 中断原因。
        reason: Option<String>,
    },
}

/// 返回服务器的控制响应。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ControlResponse {
    /// 初始化响应。
    Initialize {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 能力。
        capabilities: Vec<String>,
    },
    /// 设置模型响应。
    SetModel {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 成功状态。
        success: bool,
    },
    /// 设置最大思考令牌数响应。
    SetMaxThinkingTokens {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 成功状态。
        success: bool,
    },
    /// 设置权限模式响应。
    SetPermissionMode {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 成功状态。
        success: bool,
        /// 策略决定。
        policy: PermissionPolicy,
    },
    /// 中断响应。
    Interrupt {
        /// 请求 ID。
        #[serde(rename = "requestId")]
        request_id: String,
        /// 成功状态。
        success: bool,
    },
}

/// 权限策略决定。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PermissionPolicy {
    /// 允许标志。
    pub allow: bool,
    /// 原因。
    pub reason: Option<String>,
}

/// SDK 消息类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SdkMessage {
    /// 用户消息。
    User {
        /// 消息 UUID。
        uuid: String,
        /// 消息内容。
        content: String,
        /// 附件。
        #[serde(default)]
        attachments: Vec<Attachment>,
    },
    /// assistant 消息。
    Assistant {
        /// 消息 UUID。
        uuid: String,
        /// 消息内容。
        content: String,
    },
    /// 结果消息。
    Result {
        /// 消息 UUID。
        uuid: String,
        /// 成功状态。
        success: bool,
        /// 结果内容。
        content: Option<String>,
    },
    /// 控制请求。
    ControlRequest(ControlRequest),
    /// 控制响应。
    ControlResponse(ControlResponse),
}

/// 附件类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Attachment {
    /// 附件类型。
    #[serde(rename = "type")]
    pub attachment_type: String,
    /// 附件名称。
    pub name: Option<String>,
    /// 附件内容。
    pub content: Option<String>,
    /// 附件 URL。
    pub url: Option<String>,
}

/// 会话完成状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionDoneStatus {
    /// 已成功完成。
    Completed,
    /// 因错误失败。
    Failed,
    /// 已由用户取消。
    Cancelled,
    /// 已超时。
    TimedOut,
}

/// 会话活动类型。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionActivity {
    /// 工具已启动。
    ToolStart {
        /// 工具名称。
        tool: String,
        /// 摘要。
        summary: String,
        /// 时间戳。
        timestamp: i64,
    },
    /// 文本输出。
    Text {
        /// 内容预览。
        preview: String,
        /// 时间戳。
        timestamp: i64,
    },
    /// 结果。
    Result {
        /// 成功状态。
        success: bool,
        /// 摘要。
        summary: String,
        /// 时间戳。
        timestamp: i64,
    },
    /// 错误。
    Error {
        /// 错误消息。
        message: String,
        /// 时间戳。
        timestamp: i64,
    },
}

/// 用于活动显示的工具动词映射。
pub fn tool_verb(tool: &str) -> &'static str {
    match tool {
        "Read" => "Reading",
        "Write" => "Writing",
        "Edit" => "Editing",
        "Bash" => "Running",
        "Glob" => "Searching",
        "Grep" => "Searching",
        "WebFetch" => "Fetching",
        "WebSearch" => "Searching",
        "Task" => "Running task",
        "Agent" => "Running agent",
        "Skill" => "Running skill",
        _ => "Using",
    }
}
