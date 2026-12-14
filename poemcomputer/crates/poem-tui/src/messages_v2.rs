use crate::markdown_renderer::render_markdown_nodes_with_width_and_syntax;
use crate::text_width::{text_display_width, truncate_display_width, wrap_display_width};
use crate::theme_opencode as oc;
use crate::{TextStyle, TuiColor, TuiError, UiNode};
use chrono::{DateTime, Datelike, FixedOffset, Local, Timelike};
use poem_i18n::t;

/// 系统 API 错误的单行文案。余额不足（`billing`）不是故障而是需要用户处理的状态，
/// 用 💳 前缀并直接给出处理办法，避免被当成一般的网络错误反复重试。
fn system_api_error_text(error_code: &str, message: &str) -> String {
    if error_code == "billing" {
        format!("💳 {message}")
    } else {
        format!("✗ API error [{error_code}]: {message}")
    }
}

const LEGACY_REDACTED_THINKING_LABEL: &str = "✻ Thinking…";
const AUTO_COLLAPSE_VISIBLE_LINES: usize = 20; // 长文本显示的最大行数（头部+省略+尾部）
const SHELL_PROGRESS_VISIBLE_TAIL_LINES: usize = 5;
const BASH_OUTPUT_MAX_VISIBLE_LINES: usize = 20; // 修复：增加到面板边界，避免过早截断
const TOOL_INPUT_MAX_DISPLAY: usize = 80; // 修复：增加到面板边界，避免过早截断

/// 消息角色。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRoleV2 {
    /// 用户消息。
    User,
    /// 助手消息。
    Assistant,
    /// 工具消息。
    Tool,
    /// 思考消息。
    Thinking,
    /// 系统消息。
    System,
    /// 错误消息。
    Error,
}

impl MessageRoleV2 {
    /// 返回角色前缀。
    pub fn prefix(self) -> &'static str {
        match self {
            MessageRoleV2::User => "user",
            MessageRoleV2::Assistant => "assistant",
            MessageRoleV2::Tool => "tool",
            MessageRoleV2::Thinking => "thought",
            MessageRoleV2::System => "system",
            MessageRoleV2::Error => "error",
        }
    }

    /// 返回角色颜色。
    pub fn color(self) -> TuiColor {
        match self {
            MessageRoleV2::User => TuiColor::Suggestion,
            MessageRoleV2::Assistant => TuiColor::Text,
            MessageRoleV2::Tool => TuiColor::Dim,
            MessageRoleV2::Thinking => TuiColor::Dim,
            MessageRoleV2::System => TuiColor::Warning,
            MessageRoleV2::Error => TuiColor::Error,
        }
    }
}

fn thinking_duration_hint(text: &str) -> String {
    let trimmed = text.trim();
    if let Some(duration) = trimmed
        .split_whitespace()
        .find(|part| part.ends_with("ms") || part.ends_with('s'))
    {
        return format!(": {duration}");
    }
    String::new()
}

fn agent_listing_delta_summary_text(count: usize) -> String {
    poem_i18n::t_with_params(
        "tui.text.e75b66fab0c0",
        &[
            ("p0", &format!("{count}")),
            (
                "p1",
                &format!("{}", if count == 1 { "type" } else { "types" }),
            ),
        ],
    )
}

/// 消息块类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageBlockV2 {
    /// 纯文本。
    Text(String),
    /// Markdown 文本。
    Markdown(String),
    /// 代码块。
    Code {
        /// 语言。
        language: String,
        /// 代码内容。
        code: String,
    },
    /// 工具调用。
    ToolUse {
        /// 工具名。
        name: String,
        /// 输入摘要。
        input_summary: Option<String>,
        /// 状态。
        status: ToolStatus,
    },
    /// 工具结果。
    ToolResult {
        /// 工具名。
        name: String,
        /// 结果内容。
        content: String,
        /// 是否错误。
        is_error: bool,
        /// 用于判断计划文件的目录列表。为空时使用旧版宽松路径规则。
        plan_dirs: Vec<String>,
    },
    /// 思考内容。
    Thinking(String),
    /// 错误内容。
    Error(String),
    /// 图片引用。
    Image {
        /// 媒体类型。
        media_type: String,
    },
    /// 附件。
    Attachment {
        /// 文件名。
        filename: String,
        /// 文件大小。
        size: Option<usize>,
    },
    /// Agent listing delta 的用户可见摘要。
    AgentListingDeltaSummary {
        /// 新增 agent type 数量。
        count: usize,
    },
    /// 压缩边界。
    CompactBoundary {
        /// 压缩的消息数量。
        messages_compacted: usize,
        /// 方向。
        direction: CompactDirection,
    },
    /// 限速消息。
    RateLimit {
        /// 重试时间（秒）。
        retry_after_secs: Option<u64>,
        /// 消息内容。
        message: String,
    },
    /// 系统 API 错误。
    SystemApiError {
        /// 错误代码。
        error_code: String,
        /// 错误消息。
        message: String,
    },
    /// Bash 输入。
    BashInput {
        /// 命令。
        command: String,
    },
    /// Bash 输出。
    BashOutput {
        /// 输出内容。
        output: String,
        /// 退出码。
        exit_code: Option<i32>,
    },
    /// Hook 进度。
    HookProgress {
        /// Hook 名称。
        hook_name: String,
        /// 进度消息。
        message: String,
    },
    /// 建议消息。
    Advisor {
        /// 建议内容。
        advice: String,
    },
    /// Diff 变更。
    Diff {
        /// 文件路径。
        file_path: String,
        /// 变更类型。
        change_type: DiffChangeType,
        /// 添加行数。
        lines_added: usize,
        /// 删除行数。
        lines_removed: usize,
    },
    /// 任务状态。
    TaskStatus {
        /// 任务 ID。
        task_id: String,
        /// 任务标题。
        title: String,
        /// 状态。
        status: String,
    },
    /// 用户命令。
    UserCommand {
        /// 命令名称。
        command: String,
        /// 参数。
        args: Option<String>,
    },
    /// 关机消息。
    Shutdown {
        /// 原因。
        reason: String,
    },
    /// 计划审批消息。
    PlanApproval {
        /// 计划内容。
        plan: String,
        /// 是否已批准。
        approved: Option<bool>,
    },
    /// 任务分配消息。
    TaskAssignment {
        /// 任务 ID。
        task_id: String,
        /// 任务标题。
        title: String,
        /// 分配给谁。
        assigned_to: String,
    },
    /// 频道消息。
    UserChannel {
        /// 频道名称。
        channel: String,
        /// 消息内容。
        content: String,
    },
    /// Agent 通知消息。
    UserAgentNotification {
        /// Agent 名称。
        agent_name: String,
        /// 通知内容。
        notification: String,
    },
    /// 记忆输入消息。
    UserMemoryInput {
        /// 记忆内容。
        content: String,
    },
    /// 计划消息。
    UserPlan {
        /// 计划内容。
        plan: String,
    },
    /// 资源更新消息。
    UserResourceUpdate {
        /// 资源路径。
        resource: String,
        /// 更新类型。
        update_type: String,
    },
    /// 队友消息。
    UserTeammate {
        /// 队友名称。
        teammate: String,
        /// 消息内容。
        content: String,
    },
    /// 编辑后的思考。
    AssistantRedactedThinking {
        /// 原始思考长度。
        original_length: usize,
    },
    /// 折叠的读取/搜索内容。
    CollapsedContent {
        /// 内容类型。
        content_type: String,
        /// 折叠的行数。
        lines: usize,
    },
    /// 高亮思考文本。
    HighlightedThinking {
        /// 思考内容。
        content: String,
    },
    /// 本地命令输出。
    UserLocalCommandOutput {
        /// 命令。
        command: String,
        /// 输出。
        output: String,
    },
    /// 工具成功消息。
    UserToolSuccess {
        /// 工具名。
        tool_name: String,
        /// 结果摘要。
        summary: String,
    },
    /// 工具错误消息。
    UserToolError {
        /// 工具名。
        tool_name: String,
        /// 错误内容。
        error: String,
    },
    /// 工具拒绝消息。
    UserToolReject {
        /// 工具名。
        tool_name: String,
        /// 拒绝原因。
        reason: Option<String>,
    },
    /// 工具取消消息。
    UserToolCanceled {
        /// 工具名。
        tool_name: String,
    },
    /// 工具错误回退消息。
    FallbackToolUseError {
        /// 工具名。
        tool_name: String,
        /// 错误内容。
        error: String,
    },
    /// 工具拒绝回退消息。
    FallbackToolUseRejected {
        /// 工具名。
        tool_name: String,
    },
    /// 拒绝的计划。
    RejectedPlan {
        /// 计划内容。
        plan: String,
    },
    /// 拒绝的工具使用。
    RejectedToolUse {
        /// 工具名。
        tool_name: String,
    },
    /// 系统文本消息。
    SystemText {
        /// 消息内容。
        content: String,
    },
    /// 用户提示消息。
    UserPrompt {
        /// 提示内容。
        prompt: String,
    },
    /// 用户图片消息。
    UserImage {
        /// 媒体类型。
        media_type: String,
        /// 描述。
        description: Option<String>,
    },
    /// Shell 进度消息。
    ShellProgress {
        /// 命令。
        command: String,
        /// 已运行时间（毫秒）。
        elapsed_ms: Option<u64>,
    },
    /// 被拒绝的计划消息。
    RejectedPlanMessage {
        /// 计划内容。
        plan: String,
    },
    /// 被拒绝的工具使用消息。
    RejectedToolUseMessage {
        /// 工具名。
        tool_name: String,
        /// 输入摘要。
        input_summary: Option<String>,
        /// 原始工具输入 JSON。
        input_json: Option<String>,
        /// Write 拒绝视图类型。
        rejected_kind: Option<String>,
        /// Write update 拒绝视图的结构化 diff。
        structured_patch: Option<serde_json::Value>,
        /// Write update 拒绝视图的旧文件内容。
        original_file: Option<String>,
    },
}

/// 压缩方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactDirection {
    /// 压缩到此处之前。
    UpTo,
    /// 从此处开始压缩。
    FromThis,
}

/// Diff 变更类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffChangeType {
    /// 新增文件。
    Added,
    /// 修改文件。
    Modified,
    /// 删除文件。
    Deleted,
    /// 重命名文件。
    Renamed,
}

/// 工具状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    /// 请求中。
    Requested,
    /// 运行中。
    Running,
    /// 完成。
    Done,
    /// 失败。
    Failed,
}

/// 附着在单个 ToolUse 条目上的完整执行结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallResultV2 {
    pub content: String,
    pub is_error: bool,
}

/// 单个工具调用的展开级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolExpansion {
    /// 单行摘要，包含工具名和一段真实输入。
    Collapsed,
    /// 完整输入/命令，以及最多四行返回预览。
    Preview,
    /// 完整输入和完整返回。
    Full,
}

impl ToolStatus {
    /// 返回状态文本。
    pub fn as_str(self) -> &'static str {
        match self {
            ToolStatus::Requested => "requested",
            ToolStatus::Running => "running",
            ToolStatus::Done => "done",
            ToolStatus::Failed => "failed",
        }
    }
}

/// 消息项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageItemV2 {
    /// 角色。
    pub role: MessageRoleV2,
    /// 内容块。
    pub block: MessageBlockV2,
    /// 是否可折叠。
    pub collapsible: bool,
    /// 是否已折叠。
    pub collapsed: bool,
    /// 创建时间戳（相对秒数，用于显示）。
    pub created_at_secs: u64,
    /// 旧版 TS transcript/API 中的 ISO 时间戳。
    pub created_at_iso: Option<String>,
    /// 工具调用 ID；用于把异步结果更新回同一个可折叠条目。
    pub tool_use_id: Option<String>,
    /// 未截断的工具输入。
    pub tool_input: Option<String>,
    /// 未截断的工具返回。
    pub tool_result: Option<ToolCallResultV2>,
    /// 工具调用使用三级展开；非工具消息保持为 `Collapsed`。
    pub tool_expansion: ToolExpansion,
    /// Thinking 是否已经结束；结束后仍保留内容并显示完成态。
    pub thinking_complete: bool,
}

impl MessageItemV2 {
    /// 创建消息项。
    pub fn new(role: MessageRoleV2, block: MessageBlockV2) -> Self {
        Self {
            role,
            block,
            collapsible: false,
            collapsed: false,
            created_at_secs: 0,
            created_at_iso: None,
            tool_use_id: None,
            tool_input: None,
            tool_result: None,
            tool_expansion: ToolExpansion::Collapsed,
            thinking_complete: false,
        }
    }

    /// 设置时间戳。
    pub fn with_timestamp(mut self, secs: u64) -> Self {
        self.created_at_secs = secs;
        self
    }

    /// 设置旧版 TS 使用的 ISO 时间戳。
    pub fn with_iso_timestamp(mut self, timestamp: impl Into<String>) -> Self {
        self.created_at_iso = Some(timestamp.into());
        self
    }

    /// 设置可折叠。
    pub fn collapsible(mut self) -> Self {
        self.collapsible = true;
        self
    }

    /// 将消息配置为默认折叠的独立工具调用。
    pub fn tool_call(mut self, tool_use_id: impl Into<String>, input: impl Into<String>) -> Self {
        self.collapsible = true;
        self.collapsed = true;
        self.tool_expansion = ToolExpansion::Collapsed;
        self.tool_use_id = Some(tool_use_id.into());
        self.tool_input = Some(input.into());
        self
    }

    /// 把执行结果附着到当前工具调用，并同步终态颜色。
    pub fn finish_tool_call(&mut self, content: impl Into<String>, is_error: bool) {
        self.tool_result = Some(ToolCallResultV2 {
            content: content.into(),
            is_error,
        });
        if let MessageBlockV2::ToolUse { status, .. } = &mut self.block {
            *status = if is_error {
                ToolStatus::Failed
            } else {
                ToolStatus::Done
            };
        }
    }

    pub fn mark_thinking_complete(&mut self) {
        if matches!(self.block, MessageBlockV2::Thinking(_)) {
            self.thinking_complete = true;
        }
    }

    pub fn completed_thinking(mut self) -> Self {
        self.mark_thinking_complete();
        self
    }

    /// 切换折叠状态。
    pub fn toggle_collapse(&mut self) {
        if self.collapsible {
            if matches!(self.block, MessageBlockV2::ToolUse { .. }) {
                self.tool_expansion = match self.tool_expansion {
                    ToolExpansion::Collapsed => ToolExpansion::Full,
                    ToolExpansion::Preview => ToolExpansion::Collapsed,
                    ToolExpansion::Full => ToolExpansion::Collapsed,
                };
                self.collapsed = self.tool_expansion == ToolExpansion::Collapsed;
            } else {
                self.collapsed = !self.collapsed;
            }
        }
    }

    /// 从 QueryEvent 创建消息项。
    ///
    /// 将 poem_protocol 的 QueryEvent 转换为 TUI 显示用的 MessageItemV2。
    pub fn from_query_event(event: &poem_protocol::QueryEvent) -> Option<Self> {
        match event {
            poem_protocol::QueryEvent::AssistantDelta { text } => Some(Self::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Markdown(text.clone()),
            )),
            poem_protocol::QueryEvent::ThinkingDelta { thinking } => Some(
                Self::new(
                    MessageRoleV2::Thinking,
                    MessageBlockV2::Thinking(thinking.clone()),
                )
                .collapsible(),
            ),
            poem_protocol::QueryEvent::ToolStarted { tool_use } => {
                let input_summary = Self::summarize_tool_input(&tool_use.input_json);
                Some(
                    Self::new(
                        MessageRoleV2::Tool,
                        MessageBlockV2::ToolUse {
                            name: tool_use.name.clone(),
                            input_summary,
                            status: ToolStatus::Running,
                        },
                    )
                    .tool_call(tool_use.id.as_str(), &tool_use.input_json),
                )
            }
            poem_protocol::QueryEvent::ToolProgress {
                tool_use_id,
                message,
            } => Some(Self::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: tool_use_id.as_str().to_string(),
                    input_summary: Some(message.clone()),
                    status: ToolStatus::Running,
                },
            )),
            poem_protocol::QueryEvent::ToolFinished { result } => Some(
                Self::new(
                    MessageRoleV2::Tool,
                    MessageBlockV2::ToolResult {
                        name: result.tool_use_id.as_str().to_string(),
                        content: result.content.clone(),
                        is_error: result.is_error,
                        plan_dirs: Vec::new(),
                    },
                )
                .collapsible(),
            ),
            poem_protocol::QueryEvent::ToolFailed { tool_use_id, error } => Some(
                Self::new(
                    MessageRoleV2::Tool,
                    MessageBlockV2::ToolResult {
                        name: tool_use_id.as_str().to_string(),
                        content: error.clone(),
                        is_error: true,
                        plan_dirs: Vec::new(),
                    },
                )
                .collapsible(),
            ),
            poem_protocol::QueryEvent::Message { message } => {
                // 从消息内容提取文本
                let text = message
                    .content
                    .iter()
                    .filter_map(|block| {
                        if let poem_protocol::ContentBlock::Text { text } = block {
                            Some(text.clone())
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");

                if text.is_empty() {
                    None
                } else {
                    let role = match message.role {
                        poem_protocol::MessageRole::User => MessageRoleV2::User,
                        poem_protocol::MessageRole::Assistant => MessageRoleV2::Assistant,
                        poem_protocol::MessageRole::System => MessageRoleV2::System,
                    };
                    Some(Self::new(role, MessageBlockV2::Markdown(text)))
                }
            }
            poem_protocol::QueryEvent::PermissionRequested { request } => Some(Self::new(
                MessageRoleV2::System,
                MessageBlockV2::Text(format!(
                    "权限请求: {} - {}",
                    request.tool_name, request.reason
                )),
            )),
            poem_protocol::QueryEvent::Error { message, .. } => Some(Self::new(
                MessageRoleV2::Error,
                MessageBlockV2::Error(message.clone()),
            )),
            _ => None,
        }
    }

    /// 汇总工具输入参数。
    fn summarize_tool_input(input_json: &str) -> Option<String> {
        if input_json.is_empty() || input_json == "null" {
            return None;
        }

        // 尝试解析为 JSON 并提取关键字段
        if let Ok(json) = serde_json::from_str::<serde_json::Value>(input_json) {
            // 提取常见的关键字段
            let summary_parts: Vec<String> = json
                .as_object()
                .map(|obj| {
                    obj.iter()
                        .take(3) // 最多显示 3 个字段
                        .map(|(k, v)| {
                            let value_str = if v.is_string() {
                                // 截断长字符串，避免命令行溢出
                                let s = v.as_str().unwrap_or("");
                                truncate_value(s, 40)
                            } else if v.is_number() {
                                v.to_string()
                            } else if v.is_boolean() {
                                v.to_string()
                            } else {
                                "...".to_string()
                            };
                            format!("{}: {}", k, value_str)
                        })
                        .collect()
                })
                .unwrap_or_default();

            if summary_parts.is_empty() {
                None
            } else {
                Some(summary_parts.join(", "))
            }
        } else {
            // JSON 解析失败，返回原始字符串的前 50 个字符
            Some(input_json.chars().take(50).collect())
        }
    }
}

/// 截断工具输入字段值，过长时用 ... 表示。
fn truncate_value(s: &str, max_len: usize) -> String {
    if s.chars().count() <= max_len {
        s.to_string()
    } else {
        let end = max_len;
        let chars: Vec<char> = s.chars().collect();
        // 确保在字符边界截断
        if end < chars.len() {
            format!("{}...", chars[..end].iter().collect::<String>())
        } else {
            s.to_string()
        }
    }
}

/// 获取工具图标（opencode 风格）
fn tool_icon_for_name(name: &str) -> &'static str {
    match name {
        // Shell & 执行
        "Bash" | "Shell" => oc::ICON_SHELL,
        "PowerShell" => oc::ICON_SHELL,
        "REPL" => oc::ICON_SHELL,
        // 文件操作
        "Read" => oc::ICON_READ,
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" | "apply_patch" => oc::ICON_WRITE,
        // 搜索
        "Glob" | "Grep" => oc::ICON_GLOB,
        // 网络
        "WebFetch" | "Fetch" => oc::ICON_WEBFETCH,
        "WebSearch" => oc::ICON_WEBSEARCH,
        // Agent & 任务
        "Agent" => oc::ICON_TASK,
        "TaskCreate" | "TaskGet" | "TaskUpdate" | "TaskList" | "TaskOutput" | "TaskStop" => {
            oc::ICON_TASK
        }
        // 团队
        "TeamCreate" | "TeamDelete" => oc::ICON_TASK,
        // 定时任务
        "CronCreate" | "CronDelete" | "CronList" | "ScheduleCron" => oc::ICON_TASK,
        // 计划模式
        "EnterPlanMode" | "ExitPlanMode" => oc::ICON_LSP,
        // 工作树
        "EnterWorktree" | "ExitWorktree" => oc::ICON_LSP,
        // LSP & 代码智能
        "LSP"
        | "DocumentSymbol"
        | "WorkspaceSymbol"
        | "FindReferences"
        | "PrepareCallHierarchy"
        | "IncomingCalls"
        | "OutgoingCalls" => oc::ICON_LSP,
        // MCP
        "McpAuth" | "ListMcpResourcesTool" | "ReadMcpResourceTool" => oc::ICON_MCP,
        // 通信
        "SendMessage" | "SendUserMessage" | "AskUserQuestion" => oc::ICON_PERMISSION,
        // 通知
        "Skill" => oc::ICON_GENERIC,
        "Config" => oc::ICON_GENERIC,
        "ToolSearch" => oc::ICON_GENERIC,
        "TodoWrite" => oc::ICON_TASK,
        "Sleep" => oc::ICON_GENERIC,
        "StructuredOutput" => oc::ICON_GENERIC,
        "SuggestBackgroundPR" => oc::ICON_GENERIC,
        "VerifyPlanExecution" => oc::ICON_LSP,
        "RemoteTrigger" => oc::ICON_MCP,
        _ => oc::ICON_GENERIC,
    }
}

/// 截断工具输入摘要，用于树形渲染显示。
/// 优先提取关键信息（如 command 字段），避免显示完整 JSON。
fn truncate_tool_input(input: &str, max_len: usize) -> String {
    // 尝试解析 JSON 并提取关键字段
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(input) {
        // 优先显示 command 字段（Shell 工具）
        if let Some(cmd) = json.get("command").and_then(|v| v.as_str()) {
            return truncate_value(cmd, max_len);
        }
        // 其他工具：显示前 2 个字段
        let parts: Vec<String> = json
            .as_object()
            .map(|obj| {
                obj.iter()
                    .take(2)
                    .map(|(k, v)| {
                        let v_str = if v.is_string() {
                            v.as_str().unwrap_or("").to_string()
                        } else if v.is_number() {
                            v.to_string()
                        } else {
                            "...".to_string()
                        };
                        format!("{}={}", k, truncate_value(&v_str, 20))
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !parts.is_empty() {
            return parts.join(", ");
        }
    }
    // JSON 解析失败，直接截断
    truncate_value(input, max_len)
}

/// 消息操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageOperation {
    /// 复制消息内容。
    Copy,
    /// 删除消息。
    Delete,
    /// 重新发送。
    Resend,
}

impl MessageOperation {
    /// 返回操作名称。
    pub fn name(self) -> &'static str {
        match self {
            MessageOperation::Copy => "Copy",
            MessageOperation::Delete => "Delete",
            MessageOperation::Resend => "Resend",
        }
    }
}

/// 消息操作结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageOperationResult {
    /// 操作类型。
    pub operation: MessageOperation,
    /// 消息索引。
    pub message_index: usize,
    /// 结果内容（如复制的文本）。
    pub content: Option<String>,
}

/// 一个已经按当前 transcript 宽度渲染的视觉行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedTranscriptLine {
    pub message_index: usize,
    pub visual_index: usize,
    pub text: String,
}

impl RenderedTranscriptLine {
    pub fn display_width(&self) -> usize {
        text_display_width(&self.text)
    }
}

// Derived message-state equality must not depend on whether it was rendered.
#[derive(Debug, Clone, Default)]
struct TranscriptRenderCache {
    policy: (usize, bool, bool),
    entries: Vec<Option<(MessageItemV2, std::sync::Arc<Vec<UiNode>>)>>,
}
impl PartialEq for TranscriptRenderCache {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}
impl Eq for TranscriptRenderCache {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagesStateV2 {
    /// 消息列表。
    pub messages: Vec<MessageItemV2>,
    /// 可见行数。
    pub visible_rows: usize,
    /// 滚动偏移。
    pub offset: usize,
    /// 是否自动滚动到底部。
    pub auto_scroll: bool,
    /// 是否取消。
    pub cancelled: bool,
    /// 当前时间（秒，用于时间戳显示）。
    pub current_time_secs: u64,
    /// 是否显示消息时间戳。
    pub show_timestamps: bool,
    /// transcript 模式下是否隐藏旧 thinking block。
    pub hide_past_thinking: bool,
    /// 是否存在仍可见的 streaming thinking；TS 此时隐藏所有已完成 thinking。
    pub streaming_thinking_visible: bool,
    /// 最近操作结果。
    pub last_operation: Option<MessageOperationResult>,
    /// 选中的消息索引（用于操作）。
    pub selected_message: Option<usize>,
    /// 终端视口宽度（列数），用于对超长单行消息（如错误 JSON）折行，避免被截断遮挡。
    /// 0 表示未知宽度，渲染时退化为不折行（保持旧行为）。
    pub viewport_width: usize,
    /// 是否启用代码语法高亮；按会话保存，避免并发前端互相污染。
    pub syntax_highlighting: bool,
    render_cache: std::cell::RefCell<TranscriptRenderCache>,
    visible_headers: std::cell::RefCell<Option<Vec<(usize, usize, usize)>>>,
}

impl MessagesStateV2 {
    /// 创建消息区。
    pub fn new(visible_rows: usize) -> Result<Self, TuiError> {
        if visible_rows == 0 {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.visibleRowsMustBePositive"),
            });
        }
        Ok(Self {
            messages: Vec::new(),
            visible_rows,
            offset: 0,
            auto_scroll: true,
            cancelled: false,
            current_time_secs: 0,
            show_timestamps: false,
            hide_past_thinking: false,
            streaming_thinking_visible: false,
            last_operation: None,
            selected_message: None,
            viewport_width: 0,
            syntax_highlighting: true,
            render_cache: Default::default(),
            visible_headers: Default::default(),
        })
    }

    fn cached_message_lines(
        &self,
        index: usize,
        message: &MessageItemV2,
    ) -> std::sync::Arc<Vec<UiNode>> {
        let mut cache = self.render_cache.borrow_mut();
        let policy = (
            self.viewport_width,
            self.show_timestamps,
            self.syntax_highlighting,
        );
        if cache.policy != policy {
            cache.entries.clear();
            cache.policy = policy;
        }
        cache.entries.truncate(self.messages.len());
        if cache.entries.len() <= index {
            cache.entries.resize_with(index + 1, || None);
        }
        if let Some((previous, lines)) = &cache.entries[index] {
            if previous == message {
                return lines.clone();
            }
        }
        let lines = std::sync::Arc::new(render_message_v2_to_lines_with_syntax(
            message,
            self.show_timestamps,
            self.viewport_width,
            self.syntax_highlighting,
        ));
        cache.entries[index] = Some((message.clone(), lines.clone()));
        lines
    }

    /// 设置当前时间。
    pub fn set_time(&mut self, secs: u64) {
        self.current_time_secs = secs;
    }

    /// 设置 transcript 的终端显示宽度。
    ///
    /// 宽度变化不修改消息内容，只影响下一次物理行展开；集中通过此方法
    /// 同步可以避免布局调用方直接依赖内部字段。
    pub fn set_viewport_width(&mut self, width: usize) {
        self.viewport_width = width.max(1);
    }

    /// 设置当前消息区的代码语法高亮策略。
    pub fn set_syntax_highlighting(&mut self, enabled: bool) {
        self.syntax_highlighting = enabled;
    }

    /// 添加消息。
    pub fn push(&mut self, mut message: MessageItemV2) {
        if message.created_at_secs == 0 {
            message.created_at_secs = self.current_time_secs;
        }
        self.messages.push(message);
        if self.auto_scroll {
            self.offset = usize::MAX;
        }
    }

    /// 复制消息内容。
    pub fn copy_message(&mut self, index: usize) -> Option<String> {
        let content = self.messages.get(index).map(|m| match &m.block {
            MessageBlockV2::Text(t) => t.clone(),
            MessageBlockV2::Markdown(md) => md.clone(),
            MessageBlockV2::Code { code, .. } => code.clone(),
            MessageBlockV2::Error(e) => e.clone(),
            MessageBlockV2::Thinking(t) => t.clone(),
            other => format!("{:?}", other),
        });
        if let Some(ref text) = content {
            self.last_operation = Some(MessageOperationResult {
                operation: MessageOperation::Copy,
                message_index: index,
                content: Some(text.clone()),
            });
        }
        content
    }

    /// 删除消息。
    pub fn delete_message(&mut self, index: usize) -> bool {
        if index < self.messages.len() {
            self.messages.remove(index);
            self.last_operation = Some(MessageOperationResult {
                operation: MessageOperation::Delete,
                message_index: index,
                content: None,
            });
            true
        } else {
            false
        }
    }

    /// 选择消息（用于操作）。
    pub fn select_message(&mut self, index: usize) {
        self.selected_message = Some(index);
    }

    /// 取消选择。
    pub fn deselect_message(&mut self) {
        self.selected_message = None;
    }

    /// 获取消息内容文本。
    pub fn message_text(&self, index: usize) -> Option<String> {
        self.messages.get(index).map(|m| match &m.block {
            MessageBlockV2::Text(t) => t.clone(),
            MessageBlockV2::Markdown(md) => md.clone(),
            MessageBlockV2::Code { code, .. } => code.clone(),
            MessageBlockV2::Error(e) => e.clone(),
            MessageBlockV2::AgentListingDeltaSummary { count } => {
                agent_listing_delta_summary_text(*count)
            }
            _ => String::new(),
        })
    }

    /// 当前有限滚动上限。
    pub fn finite_scroll_max(&self) -> usize {
        let total = self.rendered_line_count();
        let rows = self.visible_rows.max(1);
        let content_rows = if total > rows {
            rows.saturating_sub(1).max(1)
        } else {
            rows
        };
        total.saturating_sub(content_rows)
    }

    /// Whether the current finite viewport is at the transcript tail.
    pub fn is_at_bottom(&self) -> bool {
        let max = self.finite_scroll_max();
        self.offset == usize::MAX || self.offset >= max
    }

    /// 滚动到底部。
    pub fn scroll_to_bottom(&mut self) {
        self.offset = self.finite_scroll_max();
    }

    /// 向下滚动。
    pub fn scroll_down(&mut self) {
        self.scroll_down_by(1);
    }

    /// 向下滚动指定行数。
    ///
    /// 批量滚动只计算一次展开后的总行数，避免高频滚轮事件重复渲染整个 transcript。
    pub fn scroll_down_by(&mut self, lines: usize) {
        let max = self.finite_scroll_max();
        let current = if self.offset == usize::MAX {
            max
        } else {
            self.offset.min(max)
        };
        self.offset = current.saturating_add(lines).min(max);
    }

    /// 向上滚动。
    pub fn scroll_up(&mut self) {
        self.scroll_up_by(1);
    }

    /// 向上滚动指定行数。
    ///
    /// 批量滚动只计算一次展开后的总行数，避免高频滚轮事件重复渲染整个 transcript。
    pub fn scroll_up_by(&mut self, lines: usize) {
        let max = self.finite_scroll_max();
        let current = if self.offset == usize::MAX {
            max
        } else {
            self.offset.min(max)
        };
        self.offset = current.saturating_sub(lines);
    }

    /// 切换自动滚动。
    pub fn toggle_auto_scroll(&mut self) {
        self.auto_scroll = !self.auto_scroll;
    }

    /// 切换时间戳显示。
    pub fn toggle_timestamps(&mut self) {
        self.show_timestamps = !self.show_timestamps;
    }

    /// 设置是否显示时间戳。
    pub fn set_show_timestamps(&mut self, show: bool) {
        self.show_timestamps = show;
    }

    /// 设置 transcript 模式下是否只显示当前 turn 的最后一个 thinking。
    pub fn set_hide_past_thinking(&mut self, hide: bool) {
        self.hide_past_thinking = hide;
    }

    /// 设置 streaming thinking 是否仍可见。
    pub fn set_streaming_thinking_visible(&mut self, visible: bool) {
        self.streaming_thinking_visible = visible;
    }

    /// 切换指定消息的折叠状态。
    pub fn toggle_collapse(&mut self, message_index: usize) {
        if let Some(message) = self.messages.get_mut(message_index) {
            message.toggle_collapse();
        }
    }

    /// Toggle a clickable summary while keeping that summary on the same viewport row.
    /// This also detaches the transcript from tail-follow mode so streaming output cannot
    /// pull the user's inspection point back to the bottom.
    pub fn toggle_collapse_at_visible_row(&mut self, row: usize) -> Option<usize> {
        let snapshot = self.visible_headers.borrow().clone();
        let (message_index, visual_index, start) = if let Some(headers) = snapshot {
            let (_, index, start) = headers
                .into_iter()
                .find(|(visible, _, _)| *visible == row)?;
            (index, 0, start)
        } else {
            self.visible_row_location(row)?
        };
        if visual_index != 0 || !self.messages.get(message_index)?.collapsible {
            return None;
        }
        self.auto_scroll = false;
        self.toggle_collapse(message_index);
        // Earlier messages are unchanged, so the clicked summary's absolute
        // start remains valid. Only its own cached layout needs regeneration.
        let start = if start == usize::MAX {
            let last = last_visible_thinking_index(
                &self.messages,
                self.hide_past_thinking,
                self.streaming_thinking_visible,
            );
            self.messages
                .iter()
                .enumerate()
                .take(message_index)
                .filter(|(index, message)| {
                    !should_hide_thinking_in_transcript(
                        *index,
                        message,
                        self.hide_past_thinking,
                        self.streaming_thinking_visible,
                        last,
                    )
                })
                .map(|(index, message)| self.cached_message_lines(index, message).len())
                .sum()
        } else {
            start
        };
        self.offset = start.saturating_sub(row).min(self.finite_scroll_max());
        Some(message_index)
    }

    /// Events may arrive after drawing and before a click. Hit-test the visible frame.
    fn capture_visible_headers(&self) {
        let last = last_visible_thinking_index(
            &self.messages,
            self.hide_past_thinking,
            self.streaming_thinking_visible,
        );
        // Tail-follow frames only need the visible suffix, never scan the full history.
        if self.auto_scroll || self.offset == usize::MAX {
            let mut ends = Vec::new();
            let mut total = 0usize;
            for (index, message) in self.messages.iter().enumerate().rev() {
                if should_hide_thinking_in_transcript(
                    index,
                    message,
                    self.hide_past_thinking,
                    self.streaming_thinking_visible,
                    last,
                ) {
                    continue;
                }
                total = total.saturating_add(self.cached_message_lines(index, message).len());
                if message.collapsible {
                    ends.push((index, total));
                }
                if total >= self.visible_rows {
                    break;
                }
            }
            let shown = total.min(self.visible_rows);
            *self.visible_headers.borrow_mut() = Some(
                ends.into_iter()
                    .filter_map(|(index, end)| {
                        (end <= shown).then_some((shown.saturating_sub(end), index, usize::MAX))
                    })
                    .collect(),
            );
            return;
        }
        let mut spans = Vec::new();
        let mut total = 0usize;
        for (index, message) in self.messages.iter().enumerate() {
            if should_hide_thinking_in_transcript(
                index,
                message,
                self.hide_past_thinking,
                self.streaming_thinking_visible,
                last,
            ) {
                continue;
            }
            if message.collapsible {
                spans.push((index, total));
            }
            total = total.saturating_add(self.cached_message_lines(index, message).len());
        }
        let following = self.auto_scroll || self.offset == usize::MAX;
        let rows = if !following && total > self.visible_rows {
            self.visible_rows.saturating_sub(1).max(1)
        } else {
            self.visible_rows.max(1)
        };
        let offset = if following {
            total.saturating_sub(rows)
        } else {
            self.offset.min(total.saturating_sub(rows))
        };
        *self.visible_headers.borrow_mut() = Some(
            spans
                .into_iter()
                .filter_map(|(index, start)| {
                    (start >= offset && start - offset < rows).then_some((
                        start.saturating_sub(offset),
                        index,
                        start,
                    ))
                })
                .collect(),
        );
    }
    /// Resolve row geometry without cloning or flattening transcript text.
    fn visible_row_location(&self, row: usize) -> Option<(usize, usize, usize)> {
        if row >= self.visible_rows {
            return None;
        }
        let last = last_visible_thinking_index(
            &self.messages,
            self.hide_past_thinking,
            self.streaming_thinking_visible,
        );
        let mut spans = Vec::with_capacity(self.messages.len());
        let mut total = 0usize;
        for (index, message) in self.messages.iter().enumerate() {
            if should_hide_thinking_in_transcript(
                index,
                message,
                self.hide_past_thinking,
                self.streaming_thinking_visible,
                last,
            ) {
                continue;
            }
            let count = self.cached_message_lines(index, message).len();
            spans.push((index, total, count));
            total = total.saturating_add(count);
        }
        let following = self.auto_scroll || self.offset == usize::MAX;
        let content_rows = if !following && total > self.visible_rows {
            self.visible_rows.saturating_sub(1).max(1)
        } else {
            self.visible_rows.max(1)
        };
        if row >= content_rows {
            return None;
        }
        let max = total.saturating_sub(content_rows);
        let offset = if following { max } else { self.offset.min(max) };
        let target = offset.saturating_add(row);
        spans.into_iter().find_map(|(index, start, count)| {
            (target >= start && target - start < count).then_some((
                index,
                target.saturating_sub(start),
                start,
            ))
        })
    }

    pub fn rendered_transcript_lines(&self) -> Vec<RenderedTranscriptLine> {
        let last_thinking_index = last_visible_thinking_index(
            &self.messages,
            self.hide_past_thinking,
            self.streaming_thinking_visible,
        );
        let mut lines = Vec::new();
        for (message_index, message) in self.messages.iter().enumerate() {
            if should_hide_thinking_in_transcript(
                message_index,
                message,
                self.hide_past_thinking,
                self.streaming_thinking_visible,
                last_thinking_index,
            ) {
                continue;
            }
            for (visual_index, node) in self
                .cached_message_lines(message_index, message)
                .iter()
                .cloned()
                .enumerate()
            {
                let text = match node {
                    UiNode::Text(text) => text.text,
                    other => crate::renderer::render_node_to_plain_text(&other),
                };
                lines.push(RenderedTranscriptLine {
                    message_index,
                    visual_index,
                    text,
                });
            }
        }
        lines
    }
    /// Resolve a transcript-local row using the same renderer as the display.
    pub fn message_index_at_visible_row(&self, row: usize) -> Option<usize> {
        self.visible_row_location(row).map(|(index, _, _)| index)
    }

    /// Only summary rows are clickable; the footer is never a message.
    pub fn is_collapsible_summary_row(&self, row: usize) -> bool {
        self.visible_row_location(row)
            .is_some_and(|(index, visual, _)| visual == 0 && self.messages[index].collapsible)
    }
    /// 渲染消息区。
    pub fn render(&self) -> Result<UiNode, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.messageAreaCancelled"),
            });
        }

        self.capture_visible_headers();
        if self.auto_scroll || self.offset == usize::MAX {
            return Ok(self.render_tail_window());
        }

        let last_thinking_index = last_visible_thinking_index(
            &self.messages,
            self.hide_past_thinking,
            self.streaming_thinking_visible,
        );

        let mut rendered_lines = Vec::new();
        for (idx, message) in self.messages.iter().enumerate() {
            if should_hide_thinking_in_transcript(
                idx,
                message,
                self.hide_past_thinking,
                self.streaming_thinking_visible,
                last_thinking_index,
            ) {
                continue;
            }
            rendered_lines.push(self.cached_message_lines(idx, message));
        }

        let total_lines: usize = rendered_lines.iter().map(|lines| lines.len()).sum();
        let indicator_needed = total_lines > self.visible_rows;
        // 仅在确实需要滚动指示器时预留一行。
        let content_rows = if indicator_needed {
            self.visible_rows.saturating_sub(1).max(1)
        } else {
            self.visible_rows.max(1)
        };
        let max_offset = total_lines.saturating_sub(content_rows);
        let offset = self.offset.min(max_offset);
        let end = (offset + content_rows).min(total_lines);

        let mut rows = Vec::new();
        let mut skip = offset;
        let mut remaining = end - offset;
        for lines in rendered_lines {
            if skip >= lines.len() {
                skip -= lines.len();
                continue;
            }
            let take = remaining.min(lines.len() - skip);
            rows.extend(lines.iter().skip(skip).take(take).cloned());
            remaining -= take;
            skip = 0;
            if remaining == 0 {
                break;
            }
        }

        // 滚动指示器
        if indicator_needed {
            rows.push(UiNode::styled_text(
                format!(
                    "[{}-{}/{} lines, {} messages]",
                    offset + 1,
                    end,
                    total_lines,
                    self.messages.len()
                ),
                TextStyle::color(oc::text_muted()),
            ));
        }

        Ok(UiNode::column(rows))
    }

    /// 从指定消息下标开始完整渲染消息。
    ///
    /// `offset` 是展开后的终端行偏移，不能用于 scrollback 追加场景。这个方法按消息
    /// 下标切片，确保多行 Markdown、diff、代码块不会导致新消息漏渲染或重复渲染。
    pub fn render_from_message_index(&self, start: usize) -> Result<UiNode, TuiError> {
        if self.cancelled {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.messageAreaCancelled"),
            });
        }

        let last_thinking_index = last_visible_thinking_index(
            &self.messages,
            self.hide_past_thinking,
            self.streaming_thinking_visible,
        );
        let mut rows = Vec::new();
        for (idx, message) in self.messages.iter().enumerate().skip(start) {
            if should_hide_thinking_in_transcript(
                idx,
                message,
                self.hide_past_thinking,
                self.streaming_thinking_visible,
                last_thinking_index,
            ) {
                continue;
            }
            rows.extend(self.cached_message_lines(idx, message).iter().cloned());
        }
        Ok(UiNode::column(rows))
    }

    fn render_tail_window(&self) -> UiNode {
        let last_thinking_index = last_visible_thinking_index(
            &self.messages,
            self.hide_past_thinking,
            self.streaming_thinking_visible,
        );
        let content_rows = self.visible_rows.max(1);
        let mut rows_reversed = Vec::new();

        for (idx, message) in self.messages.iter().enumerate().rev() {
            if should_hide_thinking_in_transcript(
                idx,
                message,
                self.hide_past_thinking,
                self.streaming_thinking_visible,
                last_thinking_index,
            ) {
                continue;
            }

            let lines = self.cached_message_lines(idx, message);
            for line in lines.iter().rev() {
                if rows_reversed.len() >= content_rows {
                    break;
                }
                rows_reversed.push(line.clone());
            }
            if rows_reversed.len() >= content_rows {
                break;
            }
        }

        rows_reversed.reverse();
        // Following the tail must fit exactly in the transcript budget.
        UiNode::column(rows_reversed)
    }

    /// 当前消息按终端行展开后的总行数。
    pub fn rendered_line_count(&self) -> usize {
        let last_thinking_index = last_visible_thinking_index(
            &self.messages,
            self.hide_past_thinking,
            self.streaming_thinking_visible,
        );
        self.messages
            .iter()
            .enumerate()
            .filter(|(idx, message)| {
                !should_hide_thinking_in_transcript(
                    *idx,
                    message,
                    self.hide_past_thinking,
                    self.streaming_thinking_visible,
                    last_thinking_index,
                )
            })
            .map(|(idx, message)| self.cached_message_lines(idx, message).len())
            .sum()
    }
}

/// 对齐 TS `Messages.tsx` 的 `lastThinkingBlockId` 计算。
///
/// `hidePastThinking` 开启时，只保留当前 turn 内最后一个已完成 thinking；
/// 如果 streaming thinking 仍可见，TS 使用特殊 `streaming` ID，从而隐藏所有
/// 已完成 thinking。向前扫描遇到真实用户输入即停止，tool_result 不算新 turn。
fn last_visible_thinking_index(
    messages: &[MessageItemV2],
    hide_past_thinking: bool,
    streaming_thinking_visible: bool,
) -> Option<usize> {
    if !hide_past_thinking || streaming_thinking_visible {
        return None;
    }

    for (idx, message) in messages.iter().enumerate().rev() {
        if matches!(message.block, MessageBlockV2::Thinking(_)) {
            return Some(idx);
        }
        if message.role == MessageRoleV2::User
            && !matches!(message.block, MessageBlockV2::ToolResult { .. })
        {
            return None;
        }
    }
    None
}

fn should_hide_thinking_in_transcript(
    idx: usize,
    message: &MessageItemV2,
    hide_past_thinking: bool,
    streaming_thinking_visible: bool,
    last_thinking_index: Option<usize>,
) -> bool {
    if !hide_past_thinking || !matches!(message.block, MessageBlockV2::Thinking(_)) {
        return false;
    }
    streaming_thinking_visible || Some(idx) != last_thinking_index
}

/// 格式化时间戳。
fn format_timestamp(secs: u64) -> String {
    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;
    if hours > 0 {
        format!("{:02}:{:02}:{:02}", hours, minutes, seconds)
    } else {
        format!("{:02}:{:02}", minutes, seconds)
    }
}

/// 对齐旧版 TS `formatBriefTimestamp()` 的 ISO 时间戳格式。
fn format_brief_timestamp(iso: &str, now: DateTime<Local>) -> Option<String> {
    let parsed = DateTime::parse_from_rfc3339(iso).ok()?;
    Some(format_brief_timestamp_from_dt(parsed, now))
}

fn format_brief_timestamp_from_dt(
    timestamp: DateTime<FixedOffset>,
    now: DateTime<Local>,
) -> String {
    let local_timestamp = timestamp.with_timezone(&Local);
    let days_ago = now
        .date_naive()
        .signed_duration_since(local_timestamp.date_naive())
        .num_days();

    if days_ago == 0 {
        format_time_like_ts(local_timestamp)
    } else if days_ago > 0 && days_ago < 7 {
        format!(
            "{}, {}",
            local_timestamp.format("%A"),
            format_time_like_ts(local_timestamp)
        )
    } else {
        format!(
            "{}, {} {}, {}",
            local_timestamp.format("%A"),
            local_timestamp.format("%b"),
            local_timestamp.day(),
            format_time_like_ts(local_timestamp)
        )
    }
}

fn format_time_like_ts(timestamp: DateTime<Local>) -> String {
    if locale_prefers_24_hour_clock() {
        timestamp.format("%H:%M").to_string()
    } else {
        let hour = timestamp.hour();
        let hour12 = match hour % 12 {
            0 => 12,
            value => value,
        };
        let marker = if hour < 12 { "AM" } else { "PM" };
        format!("{hour12}:{} {marker}", timestamp.format("%M"))
    }
}

fn locale_prefers_24_hour_clock() -> bool {
    let locale = std::env::var("LC_ALL")
        .ok()
        .filter(|value| !value.is_empty())
        .or_else(|| {
            std::env::var("LC_TIME")
                .ok()
                .filter(|value| !value.is_empty())
        })
        .or_else(|| std::env::var("LANG").ok().filter(|value| !value.is_empty()));
    let Some(locale) = locale else {
        return false;
    };
    if locale == "C" || locale == "POSIX" {
        return false;
    }
    let base = locale
        .split('.')
        .next()
        .unwrap_or("")
        .split('@')
        .next()
        .unwrap_or("")
        .replace('_', "-")
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "en-gb"
            | "en-ie"
            | "en-au"
            | "en-nz"
            | "en-za"
            | "zh-cn"
            | "zh-tw"
            | "zh-hk"
            | "ja-jp"
            | "ko-kr"
    ) || base.starts_with("de-")
        || base.starts_with("fr-")
        || base.starts_with("es-")
        || base.starts_with("it-")
        || base.starts_with("pt-")
        || base.starts_with("ru-")
        || base.starts_with("nl-")
        || base.starts_with("pl-")
        || base.starts_with("sv-")
        || base.starts_with("fi-")
        || base.starts_with("da-")
        || base.starts_with("nb-")
        || base.starts_with("cs-")
        || base.starts_with("tr-")
}

/// 渲染单条消息。
#[cfg(test)]
fn render_message_v2(message: &MessageItemV2) -> UiNode {
    UiNode::column(render_message_v2_to_lines(message, true, 0))
}

/// 把一段可能很长的消息体按终端宽度折行为多行 `UiNode::column`。
///
/// `head` 是首行前缀（如 `{ts}error: `），续行以 `indent` 对齐。当 `wrap_width`
/// 为 0 或消息体无需折行时退化为单行渲染，保持与旧行为一致。
fn render_wrapped_block(
    head: &str,
    indent: &str,
    body: &str,
    wrap_width: usize,
    style: TextStyle,
) -> UiNode {
    UiNode::column(render_wrapped_lines(head, indent, body, wrap_width, style))
}

/// 将带固定首行前缀的文本展开为受显示列宽约束的物理行。
///
/// 输入中的显式换行保持为独立逻辑行；续行始终使用 `indent`，使工具输出、
/// 代码和状态信息在窄视口中换行时不与首行前缀重叠。
fn render_wrapped_lines(
    head: &str,
    indent: &str,
    body: &str,
    wrap_width: usize,
    style: TextStyle,
) -> Vec<UiNode> {
    if wrap_width == 0 {
        return vec![UiNode::styled_text(format!("{head}{body}"), style)];
    }

    let head_width = text_display_width(head);
    let indent_width = text_display_width(indent);
    let first_budget = wrap_width.saturating_sub(head_width).max(1);
    let rest_budget = wrap_width.saturating_sub(indent_width).max(1);
    let mut rows = Vec::new();

    for (logical_index, logical_line) in body.split('\n').enumerate() {
        let first_prefix = if logical_index == 0 { head } else { indent };
        let first_budget = if logical_index == 0 {
            first_budget
        } else {
            rest_budget
        };
        let mut wrapped = wrap_display_width(logical_line, first_budget);
        if wrapped.is_empty() {
            wrapped.push(String::new());
        }
        for (line_index, line) in wrapped.into_iter().enumerate() {
            let prefix = if line_index == 0 {
                first_prefix
            } else {
                indent
            };
            rows.push(UiNode::styled_text(
                format!("{prefix}{line}"),
                style.clone(),
            ));
        }
    }

    if rows.is_empty() {
        rows.push(UiNode::styled_text(head.to_string(), style));
    }
    rows
}

/// 按时间戳显示设置渲染单条消息。
///
/// `wrap_width` 为终端可用的列宽（0 表示不折行，保持旧行为）。当消息体超长
/// （如包含完整 JSON 的错误信息）时按该宽度折行，避免被右侧边框截断遮挡。
///
/// 对于 Assistant 角色，不显示 `assistant:` 前缀，直接输出内容，提升用户体验。
/// opencode 风格：User 消息用 `┃` 左边框，Assistant 消息缩进 3 格。
#[cfg(test)]
fn render_message_v2_with_timestamps(
    message: &MessageItemV2,
    show_timestamps: bool,
    wrap_width: usize,
) -> UiNode {
    render_message_v2_with_timestamps_and_syntax(message, show_timestamps, wrap_width, true)
}

fn render_message_v2_with_timestamps_and_syntax(
    message: &MessageItemV2,
    show_timestamps: bool,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> UiNode {
    let prefix = message.role.prefix();
    let role_style = TextStyle::color(message.role.color());

    // opencode 风格：用户消息左边框，助手消息缩进
    let is_user = message.role == MessageRoleV2::User;

    let ts = timestamp_prefix(message, show_timestamps);

    // Assistant 消息不显示前缀，直接输出内容
    let is_assistant = message.role == MessageRoleV2::Assistant;

    // 折叠状态
    if message.collapsible && message.collapsed {
        let summary = match &message.block {
            MessageBlockV2::Code { language, .. } => format!("{prefix}: [{language} code]"),
            MessageBlockV2::ToolUse {
                name,
                input_summary,
                ..
            } => {
                let source = message
                    .tool_input
                    .as_deref()
                    .and_then(|input| {
                        expanded_tool_input(name, input)
                            .1
                            .lines()
                            .next()
                            .map(str::to_owned)
                    })
                    .or_else(|| input_summary.clone())
                    .unwrap_or_default();
                let change = message
                    .tool_result
                    .as_ref()
                    .and_then(|result| file_change_rows(name, &result.content))
                    .map(|(header, _)| header);
                let source = change.unwrap_or(source);
                let chrome = format!("{ts}▸ {prefix}: [{name}] ");
                let budget = wrap_width
                    .saturating_sub(text_display_width(&chrome))
                    .max(1);
                let source = source.trim();
                let preview = if text_display_width(source) > budget {
                    format!(
                        "{}…",
                        truncate_display_width(source, budget.saturating_sub(1))
                    )
                } else {
                    source.to_string()
                };
                return UiNode::styled_text(
                    if preview.is_empty() {
                        chrome.trim_end().to_string()
                    } else {
                        format!("{chrome}{preview}")
                    },
                    TextStyle::dim(),
                );
            }
            MessageBlockV2::Thinking(..) => {
                let state = if message.thinking_complete {
                    "complete"
                } else {
                    "thinking"
                };
                format!("Thought · {state}")
            }
            _ => format!("{prefix}: [...]"),
        };
        return UiNode::styled_text(format!("{ts}▸ {summary}"), TextStyle::dim());
    }

    match &message.block {
        MessageBlockV2::Text(text) => {
            if text_should_render_as_markdown(text) {
                return UiNode::column(render_markdown_text_block_to_lines(
                    message.role,
                    text,
                    prefix,
                    &ts,
                    role_style,
                    message.collapsible,
                    wrap_width,
                    syntax_highlighting,
                ));
            }
            if is_user {
                let content_prefix = "› ";
                let content_suffix = "  ";
                let content_chrome = text_display_width(content_prefix)
                    .saturating_add(text_display_width(content_suffix));
                let budget = wrap_width.saturating_sub(content_chrome).max(1);
                let wrapped = if wrap_width == 0 {
                    vec![text.clone()]
                } else {
                    wrap_display_width(text, budget)
                };
                let style = TextStyle::color_with_background(oc::text(), oc::background_element());
                let rows = wrapped
                    .iter()
                    .map(|line| {
                        let content = format!("{content_prefix}{line}{content_suffix}");
                        let padding = if wrap_width == 0 {
                            0
                        } else {
                            wrap_width.saturating_sub(text_display_width(&content))
                        };
                        UiNode::styled_text(
                            format!("{content}{}", " ".repeat(padding)),
                            style.clone(),
                        )
                    })
                    .collect::<Vec<_>>();
                let blank_width = if wrap_width == 0 {
                    wrapped
                        .iter()
                        .map(|line| text_display_width(line).saturating_add(content_chrome))
                        .max()
                        .unwrap_or(content_chrome)
                } else {
                    wrap_width
                };
                let blank = " ".repeat(blank_width);
                return UiNode::column(vec![
                    UiNode::styled_text(blank.clone(), style.clone()),
                    UiNode::column(rows),
                    UiNode::styled_text(blank, style),
                ]);
            }
            if is_assistant {
                return render_wrapped_block(
                    &format!("   {ts}"),
                    "   ",
                    text,
                    wrap_width,
                    TextStyle::color(oc::text()),
                );
            }
            render_wrapped_block(
                &format!("{ts}{prefix}: "),
                &format!("{prefix}: "),
                text,
                wrap_width,
                role_style,
            )
        }
        MessageBlockV2::Markdown(md) => {
            if is_assistant {
                let has_structured_markdown = text_should_render_as_markdown(md);
                if !has_structured_markdown {
                    let head = format!("{ts}assistant: ");
                    let mut rows = Vec::new();
                    for (logical_index, logical_line) in md.split('\n').enumerate() {
                        let logical_head = if logical_index == 0 {
                            head.as_str()
                        } else {
                            "assistant: "
                        };
                        let indent = " ".repeat(text_display_width(logical_head));
                        rows.extend(render_wrapped_lines(
                            logical_head,
                            &indent,
                            logical_line,
                            wrap_width,
                            TextStyle::color(oc::text()),
                        ));
                    }
                    return UiNode::column(rows);
                }
                // opencode 风格：助手 Markdown 缩进 3 格
                let content_width = wrap_width.saturating_sub(3).max(1);
                let mut nodes = if wrap_width == 0 {
                    crate::markdown_renderer::MarkdownRenderer::new(
                        crate::markdown_renderer::MarkdownRenderOptions {
                            syntax_highlighting,
                            ..crate::markdown_renderer::MarkdownRenderOptions::default()
                        },
                    )
                    .render(md)
                } else {
                    render_markdown_nodes_with_width_and_syntax(
                        md,
                        content_width,
                        syntax_highlighting,
                    )
                }
                .into_iter()
                .map(|node| node.with_padding_left(3))
                .collect::<Vec<_>>();
                if nodes.is_empty() {
                    nodes.push(UiNode::text(String::new()));
                }
                if !ts.is_empty() {
                    nodes.insert(0, UiNode::styled_text(format!("   {ts}"), TextStyle::dim()));
                }
                if message.collapsible {
                    nodes.insert(0, UiNode::styled_text("▾", TextStyle::dim()));
                }
                return UiNode::column(nodes);
            }
            // 用户 Markdown 消息：边框占用实际终端列，内容预算必须扣除它。
            let nodes = if is_user {
                let content_width = wrap_width.saturating_sub(text_display_width("› ")).max(1);
                render_markdown_nodes_with_width_and_syntax(md, content_width, syntax_highlighting)
            } else {
                let content_width = wrap_width
                    .saturating_sub(text_display_width(&format!("{ts}{prefix}: ")))
                    .max(1);
                render_markdown_nodes_with_width_and_syntax(md, content_width, syntax_highlighting)
            };
            let mut rows: Vec<UiNode> = nodes
                .into_iter()
                .enumerate()
                .map(|(i, node)| {
                    if is_user {
                        UiNode::row(vec![UiNode::styled_text("› ", role_style.clone()), node])
                    } else {
                        let p = if i == 0 {
                            format!("{ts}{prefix}: ")
                        } else {
                            " ".repeat(text_display_width(&format!("{ts}{prefix}: ")))
                        };
                        UiNode::row(vec![UiNode::styled_text(p, role_style.clone()), node])
                    }
                })
                .collect();
            if message.collapsible {
                rows.insert(0, UiNode::styled_text("▾", TextStyle::dim()));
            }
            UiNode::column(rows)
        }
        MessageBlockV2::Code { language, code } => {
            // Assistant 的代码块不显示前缀
            let prefix_opt = if is_assistant { None } else { Some(prefix) };
            UiNode::column(render_code_block_lines(
                Some(&ts),
                prefix_opt,
                language,
                code,
                wrap_width,
                syntax_highlighting,
            ))
        }
        MessageBlockV2::ToolUse {
            name,
            input_summary,
            status,
        } => {
            // opencode 精确格式：paddingLeft=3, 图标宽度=2
            // 格式：$ ls -la  或  → Read src/main.rs
            let tool_icon = tool_icon_for_name(name);

            // opencode 精确状态颜色：
            // 权限待确认=warning，失败=error，完成=textMuted，运行=text
            let color = match status {
                ToolStatus::Failed => oc::error(),
                ToolStatus::Requested => oc::warning(),
                ToolStatus::Done => oc::text_muted(),
                ToolStatus::Running => oc::text(),
            };

            // 工具描述：从 input_summary 提取关键信息
            let description = input_summary
                .as_deref()
                .map(|s| truncate_tool_input(s, TOOL_INPUT_MAX_DISPLAY))
                .unwrap_or_default();

            // opencode 精确：运行中用 spinner（取第一帧），完成用图标
            let icon_display = if *status == ToolStatus::Running {
                oc::SPINNER_FRAMES[0]
            } else {
                tool_icon
            };

            // opencode 精确格式：图标(2字符宽度) + 空格 + 工具名 + 描述
            // paddingLeft=3 缩进
            let line = if description.is_empty() {
                format!("   {} {}", icon_display, name)
            } else {
                format!("   {} {} {}", icon_display, name, description)
            };

            let line = if wrap_width == 0 {
                line
            } else {
                truncate_display_width(&line, wrap_width.saturating_sub(2).max(1))
            };
            if message.tool_input.is_some() || message.tool_result.is_some() {
                let mut rows = vec![UiNode::styled_text(
                    format!("   ▾ {}", line.trim_start()),
                    TextStyle::color(color),
                )];
                if let Some(input) = message.tool_input.as_deref() {
                    rows.push(UiNode::styled_text(
                        "     Input",
                        TextStyle::color(oc::text_muted()),
                    ));
                    let (language, display_input) = expanded_tool_input(name, input);
                    let display_input = bounded_tool_detail(
                        &display_input,
                        if message.tool_expansion == ToolExpansion::Preview {
                            12
                        } else {
                            400
                        },
                    );
                    rows.extend(render_code_lines_with_highlighting_policy(
                        &display_input,
                        language,
                        "     ",
                        wrap_width,
                        syntax_highlighting,
                    ));
                }
                if let Some(result) = message.tool_result.as_ref() {
                    rows.push(UiNode::styled_text(
                        if result.is_error {
                            "     Error"
                        } else {
                            "     Result"
                        },
                        TextStyle::color(if result.is_error {
                            oc::error()
                        } else {
                            oc::text_muted()
                        }),
                    ));
                    let result_content = if message.tool_expansion == ToolExpansion::Preview {
                        bounded_tool_result(name, &result.content, 4)
                    } else {
                        bounded_tool_result(name, &result.content, 400)
                    };
                    rows.extend(render_tool_detail_result_lines(
                        name,
                        &result_content,
                        result.is_error,
                        wrap_width,
                        syntax_highlighting,
                    ));
                }
                UiNode::column(rows)
            } else {
                UiNode::styled_text(line, TextStyle::color(color))
            }
        }
        MessageBlockV2::ToolResult {
            name,
            content,
            is_error,
            plan_dirs,
        } => {
            // Assistant 的工具结果不显示前缀
            let prefix_opt = if is_assistant { None } else { Some(prefix) };
            if !is_error {
                if let Some(rows) = render_read_tool_result_lines(content, Some(&ts), prefix_opt) {
                    return UiNode::column(rows);
                }
            }
            if !is_error {
                if let Some(rows) =
                    render_write_tool_result_lines(content, Some(&ts), prefix_opt, plan_dirs)
                {
                    return UiNode::column(rows);
                }
            }
            if !is_error {
                if let Some(rows) =
                    render_task_output_tool_result_lines(content, Some(&ts), prefix_opt)
                {
                    return UiNode::column(rows);
                }
            }
            // Bash 工具结果特殊处理
            if name == "Bash" {
                return UiNode::column(render_bash_tool_result_lines(
                    Some(&ts),
                    prefix_opt,
                    content,
                    *is_error,
                    wrap_width,
                    syntax_highlighting,
                ));
            }
            UiNode::column(render_tool_result_fallback_lines(
                Some(&ts),
                prefix_opt,
                name,
                content,
                *is_error,
                wrap_width,
            ))
        }
        MessageBlockV2::Thinking(text) => {
            // A collapsed thought is one clickable summary; expanded rows use a
            // fixed continuation indent so the body never drifts left.
            if message.collapsible && message.collapsed {
                let duration = thinking_duration_hint(text);
                let state = if message.thinking_complete {
                    " · complete"
                } else {
                    " · thinking"
                };
                return UiNode::styled_text(
                    format!("▸ Thought{state}{duration}"),
                    TextStyle::color(oc::text_muted()),
                );
            }
            let state = if message.thinking_complete {
                "complete"
            } else {
                "thinking"
            };
            let head = format!("{ts}▾ Thought · {state}: ");
            let indent = "             ";
            if text_should_render_as_markdown(text) {
                let content_width = wrap_width.saturating_sub(text_display_width(indent)).max(1);
                let mut rows = vec![UiNode::styled_text(
                    head,
                    TextStyle::color(oc::text_muted()),
                )];
                rows.extend(
                    render_markdown_nodes_with_width_and_syntax(
                        text,
                        content_width,
                        syntax_highlighting,
                    )
                    .into_iter()
                    .map(|node| node.with_padding_left(text_display_width(indent))),
                );
                return UiNode::column(rows);
            }
            render_wrapped_block(
                &head,
                indent,
                text,
                wrap_width,
                TextStyle::color(oc::text_muted()),
            )
        }
        MessageBlockV2::Error(text) => {
            // 保持完整的错误主体可见并将其重新流式传输到当前视口。
            render_wrapped_block(
                &format!("┃ ✗ {ts}"),
                "┃   ",
                text,
                wrap_width,
                TextStyle::color(oc::text_muted()),
            )
        }
        MessageBlockV2::Image { media_type } => {
            if is_assistant {
                UiNode::styled_text(format!("{ts}[image:{media_type}]"), TextStyle::dim())
            } else {
                UiNode::styled_text(
                    format!("{ts}{prefix}: [image:{media_type}]"),
                    TextStyle::color(oc::text_muted()),
                )
            }
        }
        MessageBlockV2::Attachment { filename, size } => {
            let size_str = size.map(|s| format!(" ({s} bytes)")).unwrap_or_default();
            if is_assistant {
                UiNode::styled_text(
                    format!("{ts}[attachment: {filename}{size_str}]"),
                    TextStyle::color(oc::text_muted()),
                )
            } else {
                UiNode::styled_text(
                    format!("{ts}{prefix}: [attachment: {filename}{size_str}]"),
                    TextStyle::color(oc::text_muted()),
                )
            }
        }
        MessageBlockV2::AgentListingDeltaSummary { count } => {
            if is_assistant {
                UiNode::styled_text(
                    format!("{ts}{}", agent_listing_delta_summary_text(*count)),
                    TextStyle::color(oc::text_muted()),
                )
            } else {
                UiNode::styled_text(
                    format!("{ts}{prefix}: {}", agent_listing_delta_summary_text(*count)),
                    TextStyle::color(oc::text_muted()),
                )
            }
        }
        MessageBlockV2::CompactBoundary {
            messages_compacted,
            direction,
        } => {
            let dir_str = match direction {
                CompactDirection::UpTo => "up to this point",
                CompactDirection::FromThis => "from this point",
            };
            UiNode::styled_text(
                format!("── compacted {messages_compacted} messages {dir_str} ──"),
                TextStyle::color(oc::text_muted()),
            )
        }
        MessageBlockV2::RateLimit {
            retry_after_secs,
            message,
        } => {
            let retry = retry_after_secs
                .map(|s| format!(" (retry in {s}s)"))
                .unwrap_or_default();
            UiNode::styled_text(
                format!("⚠ rate limit: {message}{retry}"),
                TextStyle::color(TuiColor::Warning),
            )
        }
        MessageBlockV2::SystemApiError {
            error_code,
            message,
        } => UiNode::styled_text(
            system_api_error_text(error_code, message),
            TextStyle::color(TuiColor::Error),
        ),
        MessageBlockV2::BashInput { command } => UiNode::column(render_bash_input_lines(
            Some(&ts),
            command,
            wrap_width,
            syntax_highlighting,
        )),
        MessageBlockV2::BashOutput { output, exit_code } => UiNode::column(
            render_bash_output_lines(Some(&ts), output, *exit_code, wrap_width),
        ),
        MessageBlockV2::HookProgress { hook_name, message } => {
            if is_task_output_waiting_progress(hook_name, message) {
                UiNode::styled_text(format!("{ts}{message}"), TextStyle::dim())
            } else {
                UiNode::styled_text(
                    format!("{ts}⟳ hook {hook_name}: {message}"),
                    TextStyle::color(TuiColor::AnsiCyan),
                )
            }
        }
        MessageBlockV2::Advisor { advice } => UiNode::styled_text(
            format!("{ts}💡 {advice}"),
            TextStyle::color(TuiColor::AnsiYellow),
        ),
        MessageBlockV2::Diff {
            file_path,
            change_type,
            lines_added,
            lines_removed,
        } => {
            let type_str = match change_type {
                DiffChangeType::Added => "added",
                DiffChangeType::Modified => "modified",
                DiffChangeType::Deleted => "deleted",
                DiffChangeType::Renamed => "renamed",
            };
            UiNode::styled_text(
                format!("{ts}± {file_path} ({type_str}) +{lines_added} -{lines_removed}"),
                TextStyle::color(TuiColor::AnsiCyan),
            )
        }
        MessageBlockV2::TaskStatus {
            task_id,
            title,
            status,
        } => UiNode::styled_text(
            format!("{ts}⊞ [{task_id}] {title}: {status}"),
            TextStyle::color(TuiColor::AnsiMagenta),
        ),
        MessageBlockV2::UserCommand { command, args } => {
            let args_str = args.as_deref().unwrap_or("");
            UiNode::styled_text(
                format!("{ts}❯ /{command} {args_str}"),
                TextStyle::color(TuiColor::AnsiCyan),
            )
        }
        // 新增消息类型的通用渲染
        MessageBlockV2::Shutdown { reason } => UiNode::styled_text(
            format!("{ts}⚡ Shutdown: {reason}"),
            TextStyle::color(TuiColor::Warning),
        ),
        MessageBlockV2::PlanApproval { plan, .. } => UiNode::column(vec![
            UiNode::styled_text(format!("{ts}📋 Plan Approval"), TextStyle::bold()),
            UiNode::styled_text(plan, TextStyle::default()),
        ]),
        MessageBlockV2::TaskAssignment {
            task_id,
            title,
            assigned_to,
        } => UiNode::styled_text(
            format!("{ts}📋 Task assigned to {assigned_to}: {title} [{task_id}]"),
            TextStyle::color(TuiColor::Suggestion),
        ),
        MessageBlockV2::UserChannel { channel, content } => UiNode::column(vec![
            UiNode::styled_text(
                format!("{ts}#{channel}"),
                TextStyle::color(TuiColor::AnsiCyan),
            ),
            UiNode::text(content),
        ]),
        MessageBlockV2::UserAgentNotification {
            agent_name,
            notification,
        } => UiNode::styled_text(
            format!("{ts}🔔 [{agent_name}] {notification}"),
            TextStyle::color(TuiColor::Suggestion),
        ),
        MessageBlockV2::UserMemoryInput { content } => UiNode::row(vec![
            UiNode::styled_text(format!("{ts}🧠 "), TextStyle::default()),
            UiNode::text(content),
        ]),
        MessageBlockV2::UserPlan { plan } => UiNode::column(vec![
            UiNode::styled_text(format!("{ts}📋 Plan"), TextStyle::bold()),
            UiNode::styled_text(plan, TextStyle::default()),
        ]),
        MessageBlockV2::UserResourceUpdate {
            resource,
            update_type,
        } => UiNode::styled_text(
            format!("{ts}📦 Resource {update_type}: {resource}"),
            TextStyle::dim(),
        ),
        MessageBlockV2::UserTeammate { teammate, content } => UiNode::column(vec![
            UiNode::styled_text(
                format!("{ts}👤 {teammate}"),
                TextStyle::color(TuiColor::AnsiMagenta),
            ),
            UiNode::text(content),
        ]),
        MessageBlockV2::AssistantRedactedThinking { .. } => {
            UiNode::styled_text(LEGACY_REDACTED_THINKING_LABEL, TextStyle::dim())
        }
        MessageBlockV2::CollapsedContent {
            content_type,
            lines,
        } => UiNode::styled_text(
            format!("{ts}▸ {content_type} ({lines} lines collapsed)"),
            TextStyle::dim(),
        ),
        MessageBlockV2::HighlightedThinking { content } => UiNode::row(vec![
            UiNode::styled_text(format!("{ts}💭 "), TextStyle::color(TuiColor::AnsiCyan)),
            UiNode::styled_text(content, TextStyle::color(TuiColor::AnsiCyan)),
        ]),
        MessageBlockV2::UserLocalCommandOutput { command, output } => UiNode::column(vec![
            UiNode::styled_text(
                format!("{ts}$ {command}"),
                TextStyle::color(TuiColor::Suggestion),
            ),
            UiNode::text(output),
        ]),
        MessageBlockV2::UserToolSuccess { tool_name, summary } => UiNode::styled_text(
            format!("{ts}✓ {tool_name}: {summary}"),
            TextStyle::color(TuiColor::Success),
        ),
        MessageBlockV2::UserToolError { tool_name, error } => UiNode::styled_text(
            format!("{ts}✗ {tool_name}: {error}"),
            TextStyle::color(TuiColor::Error),
        ),
        MessageBlockV2::UserToolReject { tool_name, reason } => {
            let r = reason.as_deref().unwrap_or("rejected");
            UiNode::styled_text(
                format!("{ts}⊘ {tool_name}: {r}"),
                TextStyle::color(TuiColor::Warning),
            )
        }
        MessageBlockV2::UserToolCanceled { tool_name } => {
            UiNode::styled_text(format!("{ts}⊘ {tool_name}: canceled"), TextStyle::dim())
        }
        MessageBlockV2::FallbackToolUseError { tool_name, error } => UiNode::styled_text(
            format!(
                "{ts}{}",
                fallback_tool_use_error_text_for_tui(tool_name, error)
            ),
            TextStyle::color(TuiColor::Error),
        ),
        MessageBlockV2::FallbackToolUseRejected { tool_name } => UiNode::styled_text(
            format!("{ts}⚠ {tool_name} fallback rejected"),
            TextStyle::color(TuiColor::Warning),
        ),
        MessageBlockV2::RejectedPlan { plan } => UiNode::column(vec![
            UiNode::styled_text(
                format!("{ts}⊘ Rejected Plan"),
                TextStyle::color(TuiColor::Warning),
            ),
            UiNode::styled_text(plan, TextStyle::default()),
        ]),
        MessageBlockV2::RejectedToolUse { tool_name } => UiNode::styled_text(
            format!("{ts}⊘ Rejected: {tool_name}"),
            TextStyle::color(TuiColor::Warning),
        ),
        MessageBlockV2::SystemText { content } => {
            UiNode::styled_text(format!("{ts}[system] {content}"), TextStyle::dim())
        }
        MessageBlockV2::UserPrompt { prompt } => UiNode::styled_text(
            format!("{ts}> {prompt}"),
            TextStyle::color(TuiColor::Suggestion),
        ),
        MessageBlockV2::UserImage {
            media_type,
            description,
        } => {
            let desc = description.as_deref().unwrap_or("image");
            UiNode::styled_text(format!("{ts}[{media_type}] {desc}"), TextStyle::dim())
        }
        MessageBlockV2::ShellProgress {
            command,
            elapsed_ms,
        } => {
            let elapsed = elapsed_ms
                .map(|e| format!(" ({:.1}s)", e as f64 / 1000.0))
                .unwrap_or_default();
            let language = shell_command_language(command);
            UiNode::row(vec![
                UiNode::styled_text(format!("{ts}⟳ "), TextStyle::color(TuiColor::AnsiCyan)),
                render_highlighted_line_with_policy(command, language, syntax_highlighting),
                UiNode::styled_text(elapsed, TextStyle::dim()),
            ])
        }
        MessageBlockV2::RejectedPlanMessage { plan } => UiNode::column(vec![
            UiNode::styled_text(
                format!("{ts}⊘ Plan Rejected"),
                TextStyle::color(TuiColor::Warning),
            ),
            UiNode::styled_text(plan, TextStyle::default()),
        ]),
        MessageBlockV2::RejectedToolUseMessage {
            tool_name,
            input_summary,
            input_json,
            rejected_kind,
            structured_patch,
            original_file: _,
        } => {
            if let Some(rows) = render_write_rejected_tool_use_lines(
                WriteRejectedRenderInput {
                    tool_name,
                    input_json: input_json.as_deref(),
                    rejected_kind: rejected_kind.as_deref(),
                    structured_patch: structured_patch.as_ref(),
                },
                Some(&ts),
                None,
            ) {
                return UiNode::column(rows);
            }
            let summary = input_summary.as_deref().unwrap_or("");
            UiNode::styled_text(
                format!("{ts}⊘ {tool_name} rejected{summary}"),
                TextStyle::color(TuiColor::Warning),
            )
        }
    }
}

fn render_message_v2_to_lines(
    message: &MessageItemV2,
    show_timestamps: bool,
    wrap_width: usize,
) -> Vec<UiNode> {
    render_message_v2_to_lines_with_syntax(message, show_timestamps, wrap_width, true)
}

fn render_message_v2_to_lines_with_syntax(
    message: &MessageItemV2,
    show_timestamps: bool,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    let rendered = render_message_v2_with_timestamps_and_syntax(
        message,
        show_timestamps,
        wrap_width,
        syntax_highlighting,
    );
    let lines = flatten_message_columns(rendered);
    if message.role == MessageRoleV2::User && wrap_width > 0 {
        return lines
            .into_iter()
            .map(|line| user_background_line(line, wrap_width))
            .collect();
    }
    lines
}

fn flatten_message_columns(node: UiNode) -> Vec<UiNode> {
    match node {
        UiNode::Box {
            direction: crate::Direction::Column,
            children,
            ..
        } => children
            .into_iter()
            .flat_map(flatten_message_columns)
            .collect(),
        other => vec![other],
    }
}

fn user_background_line(line: UiNode, width: usize) -> UiNode {
    let background = crate::theme_opencode::background_element();
    let line = apply_node_background(line, background);
    let padding = width.saturating_sub(message_node_width(&line));
    UiNode::row(vec![
        line,
        UiNode::styled_text(" ".repeat(padding), TextStyle::background(background)),
    ])
}

fn apply_node_background(node: UiNode, background: TuiColor) -> UiNode {
    match node {
        UiNode::Text(mut text) => {
            text.style = text.style.merge(&TextStyle::background(background));
            UiNode::Text(text)
        }
        UiNode::Box {
            direction,
            padding_left,
            children,
        } => UiNode::Box {
            direction,
            padding_left,
            children: children
                .into_iter()
                .map(|child| apply_node_background(child, background))
                .collect(),
        },
        UiNode::EmptyLine => UiNode::styled_text(String::new(), TextStyle::background(background)),
    }
}

fn message_node_width(node: &UiNode) -> usize {
    match node {
        UiNode::Text(text) => text_display_width(&text.text),
        UiNode::Box {
            direction,
            padding_left,
            children,
        } => {
            let content = match direction {
                crate::Direction::Row | crate::Direction::RowReverse => {
                    children.iter().map(message_node_width).sum()
                }
                crate::Direction::Column | crate::Direction::ColumnReverse => {
                    children.iter().map(message_node_width).max().unwrap_or(0)
                }
            };
            padding_left.saturating_add(content)
        }
        UiNode::EmptyLine => 0,
    }
}

fn expanded_tool_input(tool_name: &str, input: &str) -> (&'static str, String) {
    if matches!(
        tool_name.to_ascii_lowercase().as_str(),
        "bash" | "shell" | "powershell" | "pwsh"
    ) && let Ok(value) = serde_json::from_str::<serde_json::Value>(input)
        && let Some(command) = value.get("command").and_then(serde_json::Value::as_str)
    {
        let language = if matches!(
            tool_name.to_ascii_lowercase().as_str(),
            "powershell" | "pwsh"
        ) {
            "powershell"
        } else {
            default_shell_syntax_language()
        };
        return (language, command.to_string());
    }
    (
        "text",
        crate::tool_details::input(input).unwrap_or_else(|| input.to_string()),
    )
}

fn shell_command_language(command: &str) -> &'static str {
    let lower = command.to_ascii_lowercase();
    if lower.contains("powershell")
        || lower.contains("pwsh")
        || command.contains("Get-")
        || command.contains("Set-")
        || command.contains("Select-")
        || command.contains("Where-Object")
        || command.contains("$env:")
    {
        "powershell"
    } else if cfg!(windows) {
        // `Shell` is platform-neutral at the protocol layer.  Windows uses
        // PowerShell as its default, so render generic commands accordingly.
        "powershell"
    } else {
        "bash"
    }
}

fn default_shell_syntax_language() -> &'static str {
    if cfg!(windows) { "powershell" } else { "bash" }
}

fn tool_result_language(tool_name: &str, content: &str) -> &'static str {
    let lower = tool_name.to_ascii_lowercase();
    if lower == "bash" {
        // Bash is a historical tool name. On Windows the execution kernel maps
        // it through the native shell priority, whose default is PowerShell.
        default_shell_syntax_language()
    } else if lower == "shell" {
        // The protocol-level Shell tool uses the platform default.  Infer an
        // explicit PowerShell command when present; otherwise mirror the
        // runtime default so Windows output is not rendered as Bash.
        shell_command_language(content)
    } else if matches!(lower.as_str(), "powershell" | "pwsh") {
        "powershell"
    } else if serde_json::from_str::<serde_json::Value>(content).is_ok() {
        "json"
    } else if content.lines().any(is_unified_diff_line) {
        "diff"
    } else {
        "text"
    }
}

/// Bound work before syntax highlighting and terminal wrapping, including giant single lines.
fn bounded_tool_detail(content: &str, max_lines: usize) -> String {
    let mut out = String::new();
    for (index, line) in content.lines().enumerate() {
        if index >= max_lines || out.len() >= 65536 {
            out.push_str("\n… 内容过长，剩余内容请查看文件");
            break;
        }
        if index > 0 {
            out.push('\n');
        }
        out.extend(line.chars().take(2000));
        if line.chars().count() > 2000 {
            out.push_str(" …");
        }
    }
    out
}
fn bounded_tool_result(name: &str, content: &str, lines: usize) -> String {
    // Preserve the structured envelope until the file adapter has extracted its patch.
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "write" | "edit" | "multiedit" | "delete" | "deletefile"
    ) {
        content.to_owned()
    } else if serde_json::from_str::<serde_json::Value>(content).is_ok() {
        content.to_owned()
    } else {
        bounded_tool_detail(content, lines)
    }
}
fn file_change_rows(name: &str, content: &str) -> Option<(String, Vec<String>)> {
    if !matches!(
        name.to_ascii_lowercase().as_str(),
        "write" | "edit" | "multiedit" | "delete" | "deletefile"
    ) {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    if value
        .get("error")
        .is_some_and(|v| v.as_str().is_some_and(|s| !s.is_empty()))
        || value.get("success").and_then(|v| v.as_bool()) == Some(false)
    {
        return None;
    }
    let path = value["filePath"]
        .as_str()
        .or(value["file_path"].as_str())
        .or(value["path"].as_str())?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    let mut rows = Vec::new();
    let mut added = 0usize;
    let mut removed = 0usize;
    let mut push = |sign: char, number: usize, code: &str| {
        if sign == '+' {
            added += 1;
        } else if sign == '-' {
            removed += 1;
        }
        if rows.len() < 400 {
            rows.push(format!(
                "{sign} {number:>5} │ {}",
                code.chars().take(2000).collect::<String>()
            ));
        }
    };
    if let Some(patches) = value["structuredPatch"].as_array() {
        for patch in patches {
            let mut old = patch["oldStart"].as_u64().unwrap_or(1) as usize;
            let mut new = patch["newStart"].as_u64().unwrap_or(1) as usize;
            if let Some(lines) = patch["lines"].as_array() {
                for line in lines.iter().filter_map(|v| v.as_str()) {
                    let sign = line.chars().next().unwrap_or(' ');
                    let code = line.get(1..).unwrap_or("");
                    match sign {
                        '+' => {
                            push('+', new, code);
                            new += 1;
                        }
                        '-' => {
                            push('-', old, code);
                            old += 1;
                        }
                        ' ' => {
                            push(' ', new, code);
                            new += 1;
                            old += 1;
                        }
                        _ => {}
                    }
                }
            }
        }
    } else {
        let before = value["oldString"]
            .as_str()
            .or(value["old_string"].as_str())
            .or(value["originalFile"].as_str())
            .unwrap_or("");
        let after = value["newString"]
            .as_str()
            .or(value["new_string"].as_str())
            .or(value["content"].as_str())
            .unwrap_or("");
        for (index, line) in before.lines().enumerate() {
            push('-', index + 1, line);
        }
        for (index, line) in after.lines().enumerate() {
            push('+', index + 1, line);
        }
    }
    let operation = if name.to_ascii_lowercase().contains("delete") || value["type"] == "delete" {
        "删除"
    } else if value["type"] == "create" {
        "创建"
    } else {
        "编辑"
    };
    if added + removed > 400 {
        rows.push("… 差异较长，仅显示前 400 行".into());
    }
    Some((format!("{operation} {path}  +{added} -{removed}"), rows))
}

fn render_tool_detail_result_lines(
    tool_name: &str,
    content: &str,
    is_error: bool,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    if tool_name.eq_ignore_ascii_case("MultiEdit")
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(content)
        && let Some(edits) = value.get("edits").and_then(serde_json::Value::as_array)
    {
        let mut rows = Vec::new();
        for (index, edit) in edits.iter().enumerate().take(50) {
            let mut edit = edit.clone();
            if let Some(object) = edit.as_object_mut() {
                if !object.contains_key("filePath") {
                    if let Some(path) = value.get("filePath").or_else(|| value.get("file_path")) {
                        object.insert("filePath".into(), path.clone());
                    }
                }
            }
            rows.push(UiNode::styled_text(
                format!("     第 {} 次修改", index + 1),
                TextStyle::color(oc::text_muted()),
            ));
            rows.extend(render_tool_detail_result_lines(
                "Edit",
                &edit.to_string(),
                is_error,
                wrap_width,
                syntax_highlighting,
            ));
            if rows.len() > 800 {
                rows.truncate(800);
                rows.push(UiNode::text("     … 修改过多，仅显示部分预览"));
                break;
            }
        }
        if edits.len() > 50 {
            rows.push(UiNode::text("     … 仅显示前 50 次修改"));
        }
        return rows;
    }
    if let Some((header, lines)) = file_change_rows(tool_name, content) {
        let mut rows = render_wrapped_lines(
            "     ",
            "     ",
            &header,
            wrap_width,
            TextStyle::color(oc::text()),
        );
        for line in lines {
            let color = if line.starts_with('+') {
                oc::success()
            } else if line.starts_with('-') {
                oc::error()
            } else {
                oc::text_muted()
            };
            rows.extend(render_wrapped_lines(
                "     ",
                "     ",
                &line,
                wrap_width,
                TextStyle::color(color),
            ));
        }
        return rows;
    }
    if let Some(details) = crate::tool_details::result(tool_name, content) {
        let mut rows = Vec::new();
        for detail in details {
            rows.extend(render_wrapped_lines(
                "     ",
                "     ",
                &detail.label,
                wrap_width,
                TextStyle::color(oc::text_muted()),
            ));
            let content = bounded_tool_detail(&detail.content, 400);
            if let Some(language) = detail.language {
                rows.extend(render_tool_content_lines(
                    &content,
                    language,
                    "       ",
                    wrap_width,
                    syntax_highlighting,
                ));
            } else {
                rows.extend(render_source_lines(
                    "       ",
                    &content,
                    wrap_width,
                    TextStyle::color(if is_error || detail.error {
                        oc::error()
                    } else {
                        oc::text()
                    }),
                ));
            }
            if rows.len() > 800 {
                rows.truncate(800);
                rows.push(UiNode::styled_text(
                    "     … 结果较长，仅显示前 800 行",
                    TextStyle::color(oc::text_muted()),
                ));
                break;
            }
        }
        return rows;
    }
    let content = bounded_tool_detail(content, 400);
    let content = content.as_str();
    let language = tool_result_language(tool_name, content);
    if language == "text" {
        return render_wrapped_lines(
            "     ",
            "     ",
            content,
            wrap_width,
            TextStyle::color(if is_error {
                oc::error()
            } else {
                oc::text_muted()
            }),
        );
    }
    render_code_lines_with_highlighting_policy(
        content,
        language,
        "     ",
        wrap_width,
        syntax_highlighting,
    )
}

fn render_code_lines_with_highlighting_policy(
    content: &str,
    language: &str,
    prefix: &str,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    if syntax_highlighting {
        crate::syntax_highlight::render_code_lines_with_prefix(
            content, language, prefix, wrap_width,
        )
    } else {
        render_source_lines(prefix, content, wrap_width, TextStyle::default())
    }
}

fn render_source_lines(
    prefix: &str,
    content: &str,
    wrap_width: usize,
    style: TextStyle,
) -> Vec<UiNode> {
    let prefix = if wrap_width == 0 {
        prefix.to_owned()
    } else {
        truncate_display_width(prefix, wrap_width.saturating_sub(2))
    };
    let budget = if wrap_width == 0 {
        usize::MAX
    } else {
        wrap_width
            .saturating_sub(text_display_width(&prefix))
            .max(1)
    };
    crate::text_width::wrap_source_display_width(content, budget)
        .into_iter()
        .map(|line| UiNode::styled_text(format!("{prefix}{line}"), style.clone()))
        .collect()
}

fn render_tool_content_lines(
    content: &str,
    language: &str,
    prefix: &str,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    if language != "markdown" {
        return render_code_lines_with_highlighting_policy(
            content,
            language,
            prefix,
            wrap_width,
            syntax_highlighting,
        );
    }
    let prefix = if wrap_width == 0 {
        prefix.to_owned()
    } else {
        truncate_display_width(prefix, wrap_width.saturating_sub(2))
    };
    let width = if wrap_width == 0 {
        0
    } else {
        wrap_width
            .saturating_sub(text_display_width(&prefix))
            .max(1)
    };
    render_markdown_nodes_with_width_and_syntax(content, width, syntax_highlighting)
        .into_iter()
        .flat_map(flatten_message_columns)
        .map(|node| UiNode::row(vec![UiNode::text(prefix.clone()), node]))
        .collect()
}

fn render_highlighted_line_with_policy(
    content: &str,
    language: &str,
    syntax_highlighting: bool,
) -> UiNode {
    if syntax_highlighting {
        crate::syntax_highlight::render_highlighted_line(content, language)
    } else {
        UiNode::text(content)
    }
}

/// 返回按开关控制的时间戳前缀。
fn timestamp_prefix(message: &MessageItemV2, show_timestamps: bool) -> String {
    if !show_timestamps {
        return String::new();
    }
    if let Some(timestamp) = message
        .created_at_iso
        .as_deref()
        .and_then(|iso| format_brief_timestamp(iso, Local::now()))
    {
        return format!("{timestamp} ");
    }
    if message.created_at_secs > 0 {
        return format!("{} ", format_timestamp(message.created_at_secs));
    }
    String::new()
}

/// 渲染 Markdown 文本（增强版）。
///
/// 支持：标题、代码块、行内代码、粗体、斜体、链接、列表、引用、水平线、表格。
fn render_markdown_v2(markdown: &str) -> Vec<String> {
    let mut result = Vec::new();
    let mut in_code_block = false;
    let mut code_block_lang = String::new();

    for line in markdown.lines() {
        // 代码块围栏
        if let Some(rest) = line.strip_prefix("```") {
            if in_code_block {
                in_code_block = false;
                code_block_lang.clear();
                result.push("╰─ end ─╯".to_string());
            } else {
                in_code_block = true;
                code_block_lang = rest.trim().to_string();
                if code_block_lang.is_empty() {
                    result.push("╭─ code ─╮".to_string());
                } else {
                    result.push(format!("╭─ {} ─╮", code_block_lang));
                }
            }
            continue;
        }

        if in_code_block {
            result.push(format!("│ {line}"));
            continue;
        }

        // 空行
        if line.trim().is_empty() {
            result.push(String::new());
            continue;
        }

        // 水平线
        if line
            .trim()
            .chars()
            .all(|c| c == '-' || c == '*' || c == '_')
            && line.trim().len() >= 3
        {
            result.push("─".repeat(40));
            continue;
        }

        // 标题
        if let Some(title) = line.strip_prefix("#### ") {
            result.push(format!("▸ {}", title.to_uppercase()));
            continue;
        }
        if let Some(title) = line.strip_prefix("### ") {
            result.push(format!("▸ {}", title.to_uppercase()));
            continue;
        }
        if let Some(title) = line.strip_prefix("## ") {
            result.push(format!("▸ {}", title.to_uppercase()));
            continue;
        }
        if let Some(title) = line.strip_prefix("# ") {
            result.push(format!("▸ {}", title.to_uppercase()));
            continue;
        }

        // 引用块
        if let Some(quote) = line.strip_prefix("> ") {
            result.push(format!("│ {quote}"));
            continue;
        }

        // 无序列表
        if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            result.push(format!("  • {}", render_inline_markdown(item)));
            continue;
        }

        // 有序列表
        if let Some(pos) = line.find(". ")
            && line[..pos].chars().all(|c| c.is_ascii_digit())
        {
            let num = &line[..pos];
            let item = &line[pos + 2..];
            result.push(format!("  {num}. {}", render_inline_markdown(item)));
            continue;
        }

        // 表格行（简化渲染）
        if line.contains('|') && line.trim().starts_with('|') {
            let cells: Vec<&str> = line.split('|').filter(|s| !s.trim().is_empty()).collect();
            if !cells.is_empty() {
                // 检查是否是分隔行
                if cells
                    .iter()
                    .all(|c| c.trim().chars().all(|c| c == '-' || c == ':' || c == ' '))
                {
                    result.push(format!("  {}", "─".repeat(cells.len() * 15)));
                } else {
                    let formatted: Vec<String> =
                        cells.iter().map(|c| format!("{:<15}", c.trim())).collect();
                    result.push(format!("  {}", formatted.join("│")));
                }
                continue;
            }
        }

        // 普通文本（带行内格式）
        result.push(render_inline_markdown(line));
    }

    result
}

/// 渲染行内 Markdown 格式。
///
/// 处理：行内代码、粗体、斜体、链接。
fn render_inline_markdown(text: &str) -> String {
    let mut result = String::new();
    let mut chars = text.chars().peekable();

    while let Some(&ch) = chars.peek() {
        match ch {
            // 行内代码
            '`' => {
                chars.next();
                let mut code = String::new();
                for c in chars.by_ref() {
                    if c == '`' {
                        break;
                    }
                    code.push(c);
                }
                result.push_str(&format!("`{code}`"));
            }
            // 粗体 **text** 或 __text__
            '*' if chars.clone().nth(1) == Some('*') => {
                chars.next();
                chars.next();
                let mut bold = String::new();
                loop {
                    match chars.next() {
                        Some('*') if chars.peek() == Some(&'*') => {
                            chars.next();
                            break;
                        }
                        Some(c) => bold.push(c),
                        None => break,
                    }
                }
                result.push_str(&format!("**{bold}**"));
            }
            // 斜体 *text* 或 _text_
            '*' | '_' => {
                let marker = ch;
                chars.next();
                let mut italic = String::new();
                for c in chars.by_ref() {
                    if c == marker {
                        break;
                    }
                    italic.push(c);
                }
                result.push_str(&format!("/{italic}/"));
            }
            // 链接 [text](url)
            '[' => {
                chars.next();
                let mut link_text = String::new();
                for c in chars.by_ref() {
                    if c == ']' {
                        break;
                    }
                    link_text.push(c);
                }
                if chars.peek() == Some(&'(') {
                    chars.next();
                    let mut url = String::new();
                    for c in chars.by_ref() {
                        if c == ')' {
                            break;
                        }
                        url.push(c);
                    }
                    result.push_str(&format!("{link_text} ({url})"));
                } else {
                    result.push_str(&format!("[{link_text}]"));
                }
            }
            _ => {
                chars.next();
                result.push(ch);
            }
        }
    }

    result
}

fn render_markdown_v2_with_width(markdown: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut result = Vec::new();
    let mut in_code_block = false;

    for line in markdown.lines() {
        if let Some(rest) = line.strip_prefix("```") {
            if in_code_block {
                in_code_block = false;
                result.push("╰─ end ─╯".to_string());
            } else {
                in_code_block = true;
                let language = rest.trim();
                result.push(if language.is_empty() {
                    "╭─ code ─╮".to_string()
                } else {
                    format!("╭─ {language} ─╮")
                });
            }
            continue;
        }

        let rendered = if in_code_block {
            format!("│ {line}")
        } else if line.trim().is_empty() {
            String::new()
        } else if line
            .trim()
            .chars()
            .all(|c| c == '-' || c == '*' || c == '_')
            && line.trim().chars().count() >= 3
        {
            "─".repeat(width)
        } else if let Some(title) = line
            .strip_prefix("#### ")
            .or_else(|| line.strip_prefix("### "))
            .or_else(|| line.strip_prefix("## "))
            .or_else(|| line.strip_prefix("# "))
        {
            format!("▸ {}", title.to_uppercase())
        } else if let Some(quote) = line.strip_prefix("> ") {
            format!("│ {quote}")
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            format!("  • {}", render_inline_markdown(item))
        } else if let Some(pos) = line.find(". ")
            && line[..pos].chars().all(|c| c.is_ascii_digit())
        {
            format!(
                "  {}. {}",
                &line[..pos],
                render_inline_markdown(&line[pos + 2..])
            )
        } else if line.contains('|') && line.trim().starts_with('|') {
            line.to_string()
        } else {
            render_inline_markdown(line)
        };

        let wrapped = wrap_display_width(&rendered, width);
        if wrapped.is_empty() {
            result.push(String::new());
        } else {
            result.extend(wrapped);
        }
    }

    if result.is_empty() {
        result.push(String::new());
    }
    result
}

/// 渲染 Markdown 文本（向后兼容）。
pub fn render_markdown_compat(markdown: &str) -> Vec<String> {
    render_markdown_v2_with_width(markdown, 120)
}

/// 预渲染的消息行。
#[derive(Debug, Clone)]
pub struct RenderedMessageLine {
    /// 行内容节点。
    pub node: UiNode,
    /// 来源消息索引。
    pub message_index: usize,
    /// 是否为消息的第一行。
    pub is_first_line: bool,
}

/// 虚拟消息列表状态。
///
/// 支持高效的行级虚拟化，只渲染可见行。
#[derive(Debug, Clone)]
pub struct VirtualMessageListState {
    /// 预渲染的行列表。
    rendered_lines: Vec<RenderedMessageLine>,
    /// 可见行数。
    visible_rows: usize,
    /// 滚动偏移（行级）。
    offset: usize,
    /// 是否自动滚动到底部。
    pub auto_scroll: bool,
    /// 视口宽度（用于渲染）。
    width: usize,
    /// 消息列表（用于更新）。
    messages: Vec<MessageItemV2>,
    /// 是否需要重新渲染。
    dirty: bool,
}

impl VirtualMessageListState {
    /// 创建虚拟消息列表。
    pub fn new(visible_rows: usize, width: usize) -> Result<Self, TuiError> {
        if visible_rows == 0 {
            return Err(TuiError::InvalidInput {
                reason: t("tui.error.visibleRowsMustBePositive"),
            });
        }
        Ok(Self {
            rendered_lines: Vec::new(),
            visible_rows,
            offset: 0,
            auto_scroll: true,
            width,
            messages: Vec::new(),
            dirty: true,
        })
    }

    /// 添加消息。
    pub fn push(&mut self, message: MessageItemV2) {
        self.messages.push(message);
        self.dirty = true;
        if self.auto_scroll {
            self.scroll_to_bottom();
        }
    }

    /// 获取消息数量。
    pub fn message_count(&self) -> usize {
        self.messages.len()
    }

    /// 设置视口宽度。
    pub fn set_width(&mut self, width: usize) {
        if self.width != width {
            self.width = width;
            self.dirty = true;
        }
    }

    /// 设置可见行数。
    pub fn set_visible_rows(&mut self, rows: usize) {
        if rows > 0 && self.visible_rows != rows {
            self.visible_rows = rows;
            self.dirty = true;
        }
    }

    /// 重新渲染所有行。
    fn rebuild_lines(&mut self) {
        self.rendered_lines.clear();

        for (msg_idx, message) in self.messages.iter().enumerate() {
            let ts = timestamp_prefix(message, true);
            // 跳过折叠的消息（只显示摘要行）
            if message.collapsible && message.collapsed {
                let prefix = message.role.prefix();
                let summary = match &message.block {
                    MessageBlockV2::Code { language, .. } => format!("{prefix}: [{language} code]"),
                    MessageBlockV2::ToolUse { name, .. } => format!("{prefix}: [{name}]"),
                    MessageBlockV2::Thinking(..) => format!("{prefix}: [analyzing...]"),
                    _ => format!("{prefix}: [...]"),
                };
                self.rendered_lines.push(RenderedMessageLine {
                    node: UiNode::styled_text(format!("{ts}▸ {summary}"), TextStyle::dim()),
                    message_index: msg_idx,
                    is_first_line: true,
                });
                continue;
            }

            // 渲染消息为多行
            let nodes = render_message_v2_to_lines(message, true, self.width);
            for (i, node) in nodes.into_iter().enumerate() {
                self.rendered_lines.push(RenderedMessageLine {
                    node,
                    message_index: msg_idx,
                    is_first_line: i == 0,
                });
            }
        }

        self.dirty = false;
    }

    /// 确保行列表是最新的。
    fn ensure_current(&mut self) {
        if self.dirty {
            self.rebuild_lines();
        }
    }

    /// 滚动到底部。
    pub fn scroll_to_bottom(&mut self) {
        self.ensure_current();
        self.offset = self.rendered_lines.len().saturating_sub(self.visible_rows);
    }

    /// 向下滚动一行。
    pub fn scroll_down(&mut self) {
        self.ensure_current();
        let max = self.rendered_lines.len().saturating_sub(self.visible_rows);
        self.offset = (self.offset + 1).min(max);
    }

    /// 向上滚动一行。
    pub fn scroll_up(&mut self) {
        self.offset = self.offset.saturating_sub(1);
    }

    /// 向下滚动一页。
    pub fn scroll_page_down(&mut self) {
        self.ensure_current();
        let max = self.rendered_lines.len().saturating_sub(self.visible_rows);
        self.offset = (self.offset + self.visible_rows).min(max);
    }

    /// 向上滚动一页。
    pub fn scroll_page_up(&mut self) {
        self.offset = self.offset.saturating_sub(self.visible_rows);
    }

    /// 滚动到指定消息。
    pub fn scroll_to_message(&mut self, message_index: usize) {
        self.ensure_current();
        if let Some(line_idx) = self
            .rendered_lines
            .iter()
            .position(|line| line.message_index == message_index && line.is_first_line)
        {
            self.offset = line_idx;
        }
    }

    /// 切换自动滚动。
    pub fn toggle_auto_scroll(&mut self) {
        self.auto_scroll = !self.auto_scroll;
    }

    /// 切换指定消息的折叠状态。
    pub fn toggle_collapse(&mut self, message_index: usize) {
        if let Some(msg) = self.messages.get_mut(message_index)
            && msg.collapsible
        {
            msg.toggle_collapse();
            self.dirty = true;
        }
    }

    /// 获取总行数。
    pub fn total_lines(&self) -> usize {
        self.rendered_lines.len()
    }

    ///
    /// Rows are measured after wrapping, padding, and collapse, so callers must
    /// not approximate this from raw `text.lines()` counts.
    pub fn message_index_at_visible_row(&mut self, row: usize) -> Option<usize> {
        self.ensure_current();
        self.rendered_lines
            .get(self.offset.saturating_add(row))
            .map(|line| line.message_index)
    }

    /// Whether a rendered row is the clickable summary line of a collapsible item.
    pub fn is_collapsible_summary_row(&mut self, row: usize) -> bool {
        self.ensure_current();
        let absolute = self.offset.saturating_add(row);
        self.rendered_lines
            .get(absolute)
            .filter(|line| line.is_first_line)
            .and_then(|line| self.messages.get(line.message_index))
            .is_some_and(|message| message.collapsible)
    }

    /// 获取可见行范围。
    pub fn visible_range(&self) -> (usize, usize) {
        let end = (self.offset + self.visible_rows).min(self.rendered_lines.len());
        (self.offset, end)
    }

    /// 渲染可见行。
    pub fn render(&mut self) -> UiNode {
        self.ensure_current();

        let mut rows = Vec::new();
        let end = (self.offset + self.visible_rows).min(self.rendered_lines.len());

        for line in &self.rendered_lines[self.offset..end] {
            rows.push(line.node.clone());
        }

        // 滚动指示器
        if self.rendered_lines.len() > self.visible_rows {
            let total = self.rendered_lines.len();
            let visible_end = end;
            rows.push(UiNode::styled_text(
                format!(
                    "[{}-{}/{} lines, {} messages]",
                    self.offset + 1,
                    visible_end,
                    total,
                    self.messages.len()
                ),
                TextStyle::color(oc::text_muted()),
            ));
        }

        UiNode::column(rows)
    }

    /// 搜索消息内容。
    pub fn search(&self, query: &str) -> Vec<usize> {
        let query_lower = query.to_lowercase();
        self.messages
            .iter()
            .enumerate()
            .filter_map(|(i, msg)| {
                let text = message_to_text(msg);
                if text.to_lowercase().contains(&query_lower) {
                    Some(i)
                } else {
                    None
                }
            })
            .collect()
    }

    /// 滚动到下一个搜索结果。
    pub fn scroll_to_next_match(&mut self, matches: &[usize], current_index: usize) {
        if matches.is_empty() {
            return;
        }
        let next_idx = (current_index + 1) % matches.len();
        self.scroll_to_message(matches[next_idx]);
    }

    /// 滚动到上一个搜索结果。
    pub fn scroll_to_prev_match(&mut self, matches: &[usize], current_index: usize) {
        if matches.is_empty() {
            return;
        }
        let prev_idx = if current_index == 0 {
            matches.len() - 1
        } else {
            current_index - 1
        };
        self.scroll_to_message(matches[prev_idx]);
    }

    /// 清空消息。
    pub fn clear(&mut self) {
        self.messages.clear();
        self.rendered_lines.clear();
        self.offset = 0;
        self.dirty = true;
    }

    /// 导出为纯文本。
    pub fn to_plain_text(&self) -> String {
        self.messages
            .iter()
            .map(message_to_text)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

const WRITE_CREATE_MAX_PREVIEW_LINES: usize = 10;

fn render_read_tool_result_lines(
    content: &str,
    timestamp_prefix: Option<&str>,
    role_prefix: Option<&str>,
) -> Option<Vec<UiNode>> {
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    let result_type = value.get("type")?.as_str()?;
    if !matches!(
        result_type,
        "text" | "image" | "pdf" | "parts" | "notebook" | "file_unchanged"
    ) {
        return None;
    }
    let line_prefix = match (timestamp_prefix, role_prefix) {
        (Some(ts), Some(prefix)) => format!("{ts}{prefix}: "),
        _ => String::new(),
    };
    let text = match result_type {
        "text" => {
            let file = value.get("file")?;
            let num_lines = file.get("numLines")?.as_u64()?;
            let unit = if num_lines == 1 { "line" } else { "lines" };
            format!("Read {num_lines} {unit}")
        }
        "image" => {
            let original_size = value.get("file")?.get("originalSize")?.as_u64()?;
            format!("Read image ({})", format_file_size_for_tui(original_size))
        }
        "pdf" => {
            let original_size = value.get("file")?.get("originalSize")?.as_u64()?;
            format!("Read PDF ({})", format_file_size_for_tui(original_size))
        }
        "parts" => {
            let file = value.get("file")?;
            let count = file.get("count")?.as_u64()?;
            let original_size = file.get("originalSize")?.as_u64()?;
            let unit = if count == 1 { "page" } else { "pages" };
            format!(
                "Read {count} {unit} ({})",
                format_file_size_for_tui(original_size)
            )
        }
        "notebook" => {
            let cells = value.get("file").and_then(|file| file.get("cells"));
            let cell_count = cells.and_then(serde_json::Value::as_array).map(Vec::len);
            if cell_count.unwrap_or(0) == 0 {
                return Some(vec![UiNode::styled_text(
                    format!("{line_prefix}No cells found in notebook"),
                    TextStyle::color(TuiColor::Error),
                )]);
            }
            let count = cell_count.unwrap_or(0);
            let unit = if count == 1 { "cell" } else { "cells" };
            format!("Read {count} {unit}")
        }
        "file_unchanged" => "Unchanged since last read".to_string(),
        _ => return None,
    };
    let style = TextStyle::color(oc::text_muted());
    Some(vec![UiNode::styled_text(
        format!("{line_prefix}{text}"),
        style,
    )])
}

fn render_task_output_tool_result_lines(
    content: &str,
    timestamp_prefix: Option<&str>,
    role_prefix: Option<&str>,
) -> Option<Vec<UiNode>> {
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    let retrieval_status = value.get("retrieval_status")?.as_str()?;
    if !matches!(retrieval_status, "success" | "timeout" | "not_ready") {
        return None;
    }
    let line_prefix = match (timestamp_prefix, role_prefix) {
        (Some(ts), Some(prefix)) => format!("{ts}{prefix}: "),
        _ => String::new(),
    };
    let task = value.get("task")?;
    if task.is_null() {
        return Some(vec![UiNode::styled_text(
            format!("{line_prefix}No task output available"),
            TextStyle::dim(),
        )]);
    }
    let task_type = task.get("task_type")?.as_str()?;
    let status = task
        .get("status")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let description = task
        .get("description")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let output = task
        .get("output")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let exit_code = task
        .get("exitCode")
        .and_then(serde_json::Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
    let result = task
        .get("result")
        .and_then(serde_json::Value::as_str)
        .unwrap_or(output);
    let error = task.get("error").and_then(serde_json::Value::as_str);

    match task_type {
        "local_agent" => render_local_agent_task_output_lines(
            &line_prefix,
            retrieval_status,
            status,
            description,
            result,
            error,
        ),
        "remote_agent" => Some(render_remote_agent_task_output_lines(
            &line_prefix,
            description,
            status,
            output,
        )),
        "local_bash" => Some(render_bash_task_output_lines(
            &line_prefix,
            output,
            error,
            exit_code,
        )),
        _ => Some(render_generic_task_output_lines(
            &line_prefix,
            description,
            status,
            output,
        )),
    }
}

fn is_task_output_waiting_progress(hook_name: &str, message: &str) -> bool {
    hook_name == "tool"
        && message.contains("Waiting for task (esc to give additional instructions)")
}

fn render_local_agent_task_output_lines(
    line_prefix: &str,
    retrieval_status: &str,
    status: &str,
    _description: &str,
    _result: &str,
    _error: Option<&str>,
) -> Option<Vec<UiNode>> {
    if retrieval_status == "success" {
        return Some(vec![UiNode::styled_text(
            format!("{line_prefix}Read output (Ctrl+O to expand)"),
            TextStyle::dim(),
        )]);
    }
    if retrieval_status == "timeout" || retrieval_status == "not_ready" || status == "running" {
        return Some(vec![UiNode::styled_text(
            format!("{line_prefix}Task is still running…"),
            TextStyle::dim(),
        )]);
    }
    Some(vec![UiNode::styled_text(
        format!("{line_prefix}Task not ready"),
        TextStyle::dim(),
    )])
}

fn render_bash_task_output_lines(
    line_prefix: &str,
    stdout: &str,
    stderr_like: Option<&str>,
    exit_code: Option<i32>,
) -> Vec<UiNode> {
    if is_shell_image_output(stdout) {
        return vec![UiNode::styled_text(
            format!("{line_prefix}[Image data detected and sent to Poem]"),
            TextStyle::dim(),
        )];
    }
    let (stderr_without_sandbox, _) =
        remove_sandbox_violation_tags(stderr_like.unwrap_or_default());
    let (stderr, cwd_reset_warning) = extract_shell_cwd_reset_warning(&stderr_without_sandbox);
    let mut rows = Vec::new();
    let stdout = stdout.trim_end();
    if !stdout.is_empty() {
        for (index, line) in stdout.lines().enumerate() {
            let prefix = if index == 0 { line_prefix } else { "" };
            rows.push(UiNode::styled_text(
                format!("{prefix}{line}"),
                TextStyle::default(),
            ));
        }
    }
    if !stderr.trim().is_empty() {
        for line in stderr.trim().lines() {
            rows.push(UiNode::styled_text(
                format!("{line_prefix}{line}"),
                TextStyle::color(TuiColor::Error),
            ));
        }
    }
    if let Some(warning) = cwd_reset_warning {
        rows.push(UiNode::styled_text(
            format!("{line_prefix}{warning}"),
            TextStyle::dim(),
        ));
    }
    if rows.is_empty() {
        rows.push(UiNode::styled_text(
            format!("{line_prefix}{}", shell_empty_output_message(exit_code)),
            TextStyle::dim(),
        ));
    }
    rows
}

fn shell_empty_output_message(exit_code: Option<i32>) -> String {
    match exit_code {
        Some(code) if code != 0 => format!("Exit code {code}"),
        _ => "(No output)".to_string(),
    }
}

fn is_shell_image_output(stdout: &str) -> bool {
    let trimmed = stdout.trim();
    trimmed.starts_with("data:image/") && trimmed.contains(";base64,")
}

fn remove_sandbox_violation_tags(stderr: &str) -> (String, bool) {
    let Some(start) = stderr.find("<sandbox_violations>") else {
        return (stderr.to_string(), false);
    };
    let Some(relative_end) = stderr[start..].find("</sandbox_violations>") else {
        return (stderr.to_string(), false);
    };
    let end = start + relative_end + "</sandbox_violations>".len();
    let mut cleaned = String::new();
    cleaned.push_str(&stderr[..start]);
    cleaned.push_str(&stderr[end..]);
    (cleaned.trim().to_string(), true)
}

fn extract_shell_cwd_reset_warning(stderr: &str) -> (String, Option<String>) {
    let mut lines = stderr.lines().collect::<Vec<_>>();
    let Some(last) = lines.last().copied() else {
        return (stderr.to_string(), None);
    };
    let trimmed = last.trim();
    if !trimmed.starts_with("Shell cwd was reset to ") {
        return (stderr.to_string(), None);
    }
    lines.pop();
    (
        lines.join("\n").trim().to_string(),
        Some(trimmed.to_string()),
    )
}

fn render_remote_agent_task_output_lines(
    line_prefix: &str,
    description: &str,
    status: &str,
    output: &str,
) -> Vec<UiNode> {
    let mut rows = vec![UiNode::styled_text(
        format!("{line_prefix}  {description} [{status}]"),
        TextStyle::default(),
    )];
    if !output.is_empty() {
        rows.push(UiNode::styled_text(
            "     (Ctrl+O to expand)",
            TextStyle::dim(),
        ));
    }
    rows
}

fn render_generic_task_output_lines(
    line_prefix: &str,
    description: &str,
    status: &str,
    output: &str,
) -> Vec<UiNode> {
    let mut rows = vec![UiNode::styled_text(
        format!("{line_prefix}  {description} [{status}]"),
        TextStyle::default(),
    )];
    if !output.is_empty() {
        rows.push(UiNode::styled_text(
            format!("    {}", take_prefix_chars(output, 500)),
            TextStyle::default(),
        ));
    }
    rows
}

fn take_prefix_chars(value: &str, limit: usize) -> String {
    value.chars().take(limit).collect()
}

fn format_file_size_for_tui(size_in_bytes: u64) -> String {
    let kb = size_in_bytes as f64 / 1024.0;
    if kb < 1.0 {
        return format!("{size_in_bytes} bytes");
    }
    if kb < 1024.0 {
        return format_one_decimal_without_trailing_zero(kb) + "KB";
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format_one_decimal_without_trailing_zero(mb) + "MB";
    }
    let gb = mb / 1024.0;
    format_one_decimal_without_trailing_zero(gb) + "GB"
}

fn format_one_decimal_without_trailing_zero(value: f64) -> String {
    let formatted = format!("{value:.1}");
    formatted
        .strip_suffix(".0")
        .unwrap_or(&formatted)
        .to_string()
}

fn render_write_tool_result_lines(
    content: &str,
    timestamp_prefix: Option<&str>,
    role_prefix: Option<&str>,
    plan_dirs: &[String],
) -> Option<Vec<UiNode>> {
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    let result_type = value.get("type")?.as_str()?;
    let file_path = value.get("filePath")?.as_str()?;
    let content = value.get("content")?.as_str()?;
    let line_prefix = match (timestamp_prefix, role_prefix) {
        (Some(ts), Some(prefix)) => format!("{ts}{prefix}: "),
        _ => String::new(),
    };
    match result_type {
        "create" => Some(render_write_create_result_lines(
            &line_prefix,
            file_path,
            content,
            plan_dirs,
        )),
        "update" => Some(render_write_update_result_lines(
            &line_prefix,
            file_path,
            &value,
            plan_dirs,
        )),
        _ => None,
    }
}

fn render_write_create_result_lines(
    prefix: &str,
    file_path: &str,
    content: &str,
    plan_dirs: &[String],
) -> Vec<UiNode> {
    if is_plan_file_path_for_tui_with_dirs(file_path, plan_dirs) {
        return vec![UiNode::styled_text(
            format!("{prefix}/plan to preview"),
            TextStyle::dim(),
        )];
    }
    let num_lines = count_write_visible_lines(content);

    // 新格式: ● Create(file_path) + Added N lines
    let mut rows = vec![UiNode::row(vec![
        UiNode::styled_text(format!("{prefix}● "), TextStyle::color(TuiColor::Success)),
        UiNode::styled_text(
            format!("Create({})", file_path),
            TextStyle::color(TuiColor::Success),
        ),
    ])];

    // 显示添加的行数
    rows.push(UiNode::styled_text(
        format!("{prefix}  ⎿  Added {} lines", num_lines),
        TextStyle::dim(),
    ));

    // 显示内容预览（最多显示5行），使用绿色背景
    let preview_lines: Vec<&str> = content.split('\n').take(5).collect();

    for line in preview_lines {
        rows.push(UiNode::styled_text(
            format!("{prefix}      +{}", line),
            TextStyle::added_line(),
        ));
    }

    let extra_lines = num_lines.saturating_sub(5);
    if extra_lines > 0 {
        rows.push(UiNode::styled_text(
            format!("{prefix}      ... +{} more lines", extra_lines),
            TextStyle::dim(),
        ));
    }
    rows
}

fn render_write_update_result_lines(
    prefix: &str,
    file_path: &str,
    value: &serde_json::Value,
    plan_dirs: &[String],
) -> Vec<UiNode> {
    // 新格式: ● Update(file_path)
    let mut rows = vec![UiNode::row(vec![
        UiNode::styled_text(format!("{prefix}● "), TextStyle::color(TuiColor::Success)),
        UiNode::styled_text(
            format!("Update({})", file_path),
            TextStyle::color(TuiColor::Success),
        ),
    ])];

    // 统计添加/删除的行数
    let mut added_lines = 0usize;
    let mut removed_lines = 0usize;

    if let Some(hunks) = value
        .get("structuredPatch")
        .and_then(serde_json::Value::as_array)
    {
        for hunk in hunks {
            if let Some(lines) = hunk.get("lines").and_then(serde_json::Value::as_array) {
                for line in lines {
                    let Some(line) = line.as_str() else {
                        continue;
                    };
                    if line.starts_with('+') && !line.starts_with("+++") {
                        added_lines += 1;
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        removed_lines += 1;
                    }
                }
            }
        }
    }

    // 显示统计信息
    let stats = if added_lines > 0 && removed_lines > 0 {
        format!(
            "Added {} lines, Removed {} lines",
            added_lines, removed_lines
        )
    } else if added_lines > 0 {
        format!("Added {} lines", added_lines)
    } else if removed_lines > 0 {
        format!("Removed {} lines", removed_lines)
    } else {
        "Updated".to_string()
    };

    rows.push(UiNode::styled_text(
        format!("{prefix}  ⎿  {}", stats),
        TextStyle::dim(),
    ));

    // 显示diff内容，使用背景色
    if let Some(hunks) = value
        .get("structuredPatch")
        .and_then(serde_json::Value::as_array)
    {
        for hunk in hunks {
            if let Some(lines) = hunk.get("lines").and_then(serde_json::Value::as_array) {
                for line in lines {
                    let Some(line) = line.as_str() else {
                        continue;
                    };
                    let (display_line, style) = if line.starts_with('+') && !line.starts_with("+++")
                    {
                        // 添加行：绿色背景
                        (format!("      {}", line), TextStyle::added_line())
                    } else if line.starts_with('-') && !line.starts_with("---") {
                        // 删除行：红色背景
                        (format!("      {}", line), TextStyle::removed_line())
                    } else if line.starts_with("@@") {
                        // hunk header：青色
                        (
                            format!("      {}", line),
                            TextStyle::color(TuiColor::AnsiCyan),
                        )
                    } else {
                        // 上下文行：暗淡
                        (format!("      {}", line), TextStyle::dim())
                    };
                    rows.push(UiNode::styled_text(
                        format!("{prefix}{}", display_line),
                        style,
                    ));
                }
            }
        }
    }

    if is_plan_file_path_for_tui_with_dirs(file_path, plan_dirs) {
        rows.push(UiNode::styled_text(
            format!("{prefix}/plan to preview"),
            TextStyle::dim(),
        ));
    }
    rows
}

struct WriteRejectedRenderInput<'a> {
    tool_name: &'a str,
    input_json: Option<&'a str>,
    rejected_kind: Option<&'a str>,
    structured_patch: Option<&'a serde_json::Value>,
}

fn render_write_rejected_tool_use_lines(
    input: WriteRejectedRenderInput<'_>,
    timestamp_prefix: Option<&str>,
    role_prefix: Option<&str>,
) -> Option<Vec<UiNode>> {
    if !matches!(
        input.tool_name,
        "Write" | "Updated plan" | "Create" | "Update"
    ) {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(input.input_json?).ok()?;
    let file_path = value.get("file_path")?.as_str()?;
    let line_prefix = match (timestamp_prefix, role_prefix) {
        (Some(ts), Some(prefix)) => format!("{ts}{prefix}: "),
        (Some(ts), None) => ts.to_string(),
        (None, Some(prefix)) => format!("{prefix}: "),
        (None, None) => String::new(),
    };
    match input.rejected_kind.unwrap_or("create") {
        "update" => Some(render_write_rejected_update_lines(
            &line_prefix,
            file_path,
            value
                .get("content")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default(),
            input.structured_patch,
        )),
        "error" => Some(vec![UiNode::styled_text(
            format!("{line_prefix}(No changes)"),
            TextStyle::default(),
        )]),
        "edit_create" => Some(render_write_rejected_create_preview_lines(
            &line_prefix,
            file_path,
            value
                .get("new_string")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default(),
        )),
        "edit_update" => Some(render_write_rejected_update_lines(
            &line_prefix,
            file_path,
            value
                .get("new_string")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default(),
            input.structured_patch,
        )),
        _ => Some(render_write_rejected_create_preview_lines(
            &line_prefix,
            file_path,
            value
                .get("content")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default(),
        )),
    }
}

fn render_write_rejected_update_lines(
    prefix: &str,
    file_path: &str,
    content: &str,
    structured_patch: Option<&serde_json::Value>,
) -> Vec<UiNode> {
    let mut rows = vec![UiNode::styled_text(
        format!("{prefix}User rejected update to {file_path}"),
        TextStyle::dim(),
    )];
    if let Some(hunks) = structured_patch.and_then(serde_json::Value::as_array) {
        for hunk in hunks {
            if let Some(lines) = hunk.get("lines").and_then(serde_json::Value::as_array) {
                for line in lines {
                    let Some(line) = line.as_str() else {
                        continue;
                    };
                    rows.push(UiNode::styled_text(
                        format!("{prefix}{line}"),
                        TextStyle::color(oc::text_muted()),
                    ));
                }
            }
        }
    }
    if rows.len() == 1 {
        let first_line = content.split('\n').next().unwrap_or("");
        if !first_line.is_empty() {
            rows.push(UiNode::styled_text(
                format!("{prefix}{first_line}"),
                TextStyle::color(oc::text_muted()),
            ));
        }
    }
    rows
}

fn render_write_rejected_create_preview_lines(
    prefix: &str,
    file_path: &str,
    content: &str,
) -> Vec<UiNode> {
    let mut rows = vec![UiNode::styled_text(
        format!("{prefix}User rejected write to {file_path}"),
        TextStyle::dim(),
    )];
    let preview_source = if content.is_empty() {
        "(No content)"
    } else {
        content
    };
    rows.extend(
        preview_source
            .split('\n')
            .take(WRITE_CREATE_MAX_PREVIEW_LINES)
            .map(|line| UiNode::styled_text(format!("{prefix}{line}"), TextStyle::dim())),
    );
    let extra_lines = content
        .split('\n')
        .count()
        .saturating_sub(WRITE_CREATE_MAX_PREVIEW_LINES);
    if extra_lines > 0 {
        rows.push(UiNode::styled_text(
            format!("{prefix}... +{extra_lines} lines"),
            TextStyle::dim(),
        ));
    }
    rows
}

fn count_write_visible_lines(content: &str) -> usize {
    let parts = content.split('\n');
    if content.ends_with('\n') {
        parts.count().saturating_sub(1)
    } else {
        parts.count()
    }
}

fn fallback_tool_use_error_text_for_tui(tool_name: &str, error: &str) -> String {
    if tool_name == "Read" && error.contains("Note: your current working directory is") {
        return "File not found".to_string();
    }
    if let Some(error_message) = extract_tool_use_error_tag_for_tui(error) {
        match tool_name {
            "Write" => "Error writing file".to_string(),
            "Read" => {
                if error_message.contains("Note: your current working directory is") {
                    "File not found".to_string()
                } else {
                    "Error reading file".to_string()
                }
            }
            "Edit" | "MultiEdit" | "Update" | "Create" => {
                if error_message.contains("File has not been read yet") {
                    "File must be read first".to_string()
                } else if error_message.contains("Note: your current working directory is") {
                    "File not found".to_string()
                } else {
                    "Error editing file".to_string()
                }
            }
            _ => format!("⚠ {tool_name} fallback error: {error}"),
        }
    } else {
        format!("⚠ {tool_name} fallback error: {error}")
    }
}

fn extract_tool_use_error_tag_for_tui(error: &str) -> Option<&str> {
    let start = error.find("<tool_use_error>")? + "<tool_use_error>".len();
    let rest = &error[start..];
    let end = rest.find("</tool_use_error>")?;
    Some(&rest[..end])
}

fn is_plan_file_path_for_tui(file_path: &str) -> bool {
    let normalized = file_path.replace('\\', "/");
    normalized == "plans"
        || normalized.starts_with("plans/")
        || normalized.ends_with("/plans")
        || normalized.contains("/plans/")
}

fn is_plan_file_path_for_tui_with_dirs(file_path: &str, plan_dirs: &[String]) -> bool {
    if plan_dirs.is_empty() {
        return is_plan_file_path_for_tui(file_path);
    }
    let normalized_file = normalize_plan_path_for_tui(file_path);
    plan_dirs
        .iter()
        .filter(|dir| !dir.trim().is_empty())
        .map(|dir| normalize_plan_path_for_tui(dir))
        .any(|dir| normalized_file == dir || normalized_file.starts_with(&(dir + "/")))
}

fn normalize_plan_path_for_tui(path: &str) -> String {
    let mut normalized = path.replace('\\', "/");
    while normalized.ends_with('/') && normalized.len() > 1 {
        normalized.pop();
    }
    normalized
}

fn render_code_block_lines(
    ts: Option<&str>,
    prefix: Option<&str>,
    language: &str,
    code: &str,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    let ts = ts.unwrap_or("");
    let prefix = prefix.unwrap_or("");
    let language_lower = language.trim().to_ascii_lowercase();
    let is_diff = matches!(
        language_lower.as_str(),
        "diff" | "patch" | "udiff" | "unified-diff"
    );
    let muted = TextStyle::color(oc::text_muted());
    let code_prefix = format!("{prefix}: ");
    let continuation_prefix = " ".repeat(text_display_width(&code_prefix));

    let mut rows = render_wrapped_lines(
        &format!("{ts}{prefix}: "),
        &continuation_prefix,
        language,
        wrap_width,
        muted.clone(),
    );
    let (visible, hidden) = visible_head_lines(code, AUTO_COLLAPSE_VISIBLE_LINES);
    if is_diff && syntax_highlighting {
        for line in visible {
            rows.extend(render_prefixed_wrapped_lines(
                &code_prefix,
                &continuation_prefix,
                line,
                wrap_width,
                muted.clone(),
                diff_like_style(line),
            ));
        }
    } else {
        rows.extend(render_code_lines_with_highlighting_policy(
            &visible.join("\n"),
            language,
            &code_prefix,
            wrap_width,
            syntax_highlighting,
        ));
    }
    if hidden > 0 {
        rows.extend(render_wrapped_lines(
            &format!("{prefix}: "),
            &continuation_prefix,
            &format!("... {hidden} lines hidden; expand transcript for full code"),
            wrap_width,
            TextStyle::dim(),
        ));
    }
    rows.extend(render_wrapped_lines(
        &code_prefix,
        &continuation_prefix,
        language,
        wrap_width,
        muted,
    ));
    rows
}

/// Wrap body text while retaining independent styles for a fixed prefix and its content.
fn render_prefixed_wrapped_lines(
    first_prefix: &str,
    continuation_prefix: &str,
    body: &str,
    wrap_width: usize,
    prefix_style: TextStyle,
    body_style: TextStyle,
) -> Vec<UiNode> {
    if wrap_width == 0 {
        return vec![UiNode::row(vec![
            UiNode::styled_text(first_prefix, prefix_style),
            UiNode::styled_text(body, body_style),
        ])];
    }

    let first_budget = wrap_width
        .saturating_sub(text_display_width(first_prefix))
        .max(1);
    let continuation_budget = wrap_width
        .saturating_sub(text_display_width(continuation_prefix))
        .max(1);
    let mut rows = Vec::new();

    for (logical_index, logical_line) in body.split('\n').enumerate() {
        let budget = if logical_index == 0 {
            first_budget
        } else {
            continuation_budget
        };
        let mut wrapped = wrap_display_width(logical_line, budget);
        if wrapped.is_empty() {
            wrapped.push(String::new());
        }
        for (line_index, line) in wrapped.into_iter().enumerate() {
            let prefix = if logical_index == 0 && line_index == 0 {
                first_prefix
            } else {
                continuation_prefix
            };
            rows.push(UiNode::row(vec![
                UiNode::styled_text(prefix, prefix_style.clone()),
                UiNode::styled_text(line, body_style.clone()),
            ]));
        }
    }

    if rows.is_empty() {
        rows.push(UiNode::row(vec![
            UiNode::styled_text(first_prefix, prefix_style),
            UiNode::styled_text("", body_style),
        ]));
    }
    rows
}

fn render_bash_input_lines(
    ts: Option<&str>,
    command: &str,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    let ts = ts.unwrap_or("");
    let mut rows = vec![UiNode::EmptyLine];
    let lines: Vec<&str> = command.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        let prefix = if index == 0 {
            format!("{ts}$ ")
        } else {
            "  ".to_string()
        };
        let continuation = " ".repeat(text_display_width(&prefix));
        let first_budget = wrap_width
            .saturating_sub(text_display_width(&prefix))
            .max(1);
        let continuation_budget = wrap_width
            .saturating_sub(text_display_width(&continuation))
            .max(1);
        let wrapped = if wrap_width == 0 {
            vec![line.to_string()]
        } else {
            wrap_display_width(line, first_budget.max(continuation_budget))
        };
        for (wrapped_index, segment) in wrapped.into_iter().enumerate() {
            rows.push(UiNode::row(vec![
                UiNode::styled_text(
                    if wrapped_index == 0 {
                        prefix.clone()
                    } else {
                        continuation.clone()
                    },
                    TextStyle::color(oc::primary()),
                ),
                render_highlighted_line_with_policy(
                    &segment,
                    default_shell_syntax_language(),
                    syntax_highlighting,
                ),
            ]));
        }
    }
    if lines.is_empty() {
        rows.push(UiNode::styled_text(
            format!("{ts}$ "),
            TextStyle::color(oc::primary()),
        ));
    }
    rows.push(UiNode::EmptyLine);
    rows
}

fn render_bash_output_lines(
    ts: Option<&str>,
    output: &str,
    exit_code: Option<i32>,
    wrap_width: usize,
) -> Vec<UiNode> {
    let ts = ts.unwrap_or("");
    let trimmed = output.trim_end();
    let mut rows = Vec::new();
    let output_lines: Vec<&str> = trimmed.lines().collect();
    let hidden = output_lines
        .len()
        .saturating_sub(SHELL_PROGRESS_VISIBLE_TAIL_LINES);
    let visible = if hidden > 0 {
        &output_lines[hidden..]
    } else {
        output_lines.as_slice()
    };

    if visible.is_empty() {
        rows.push(UiNode::styled_text(
            format!("{ts}⎿ no output"),
            TextStyle::dim(),
        ));
    } else {
        for (index, line) in visible.iter().enumerate() {
            let marker = if index == 0 {
                format!("{ts}⎿ ")
            } else {
                "  ".to_string()
            };
            let continuation = " ".repeat(text_display_width(&marker));
            rows.extend(render_prefixed_wrapped_lines(
                &marker,
                &continuation,
                line,
                wrap_width,
                TextStyle::dim(),
                render_terminal_output_style(line, exit_code),
            ));
        }
    }

    if hidden > 0 {
        rows.push(UiNode::styled_text(
            format!("  +{hidden} lines"),
            TextStyle::dim(),
        ));
    }

    if let Some(code) = exit_code {
        let style = if code == 0 {
            TextStyle::color(TuiColor::Success)
        } else {
            TextStyle::color(TuiColor::Warning)
        };
        rows.push(UiNode::styled_text(format!("  exit {code}"), style));
    }
    rows
}

/// 渲染 Bash 工具结果（新格式）。
///
/// 显示：
/// - 命令输出内容
/// - 输出行数统计
/// - 执行时间（如果可用）
fn render_bash_tool_result_lines(
    ts: Option<&str>,
    prefix: Option<&str>,
    content: &str,
    is_error: bool,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    let ts = ts.unwrap_or("");
    let prefix_str = prefix.unwrap_or("");
    let line_prefix = if !ts.is_empty() || !prefix_str.is_empty() {
        format!("{ts}{prefix_str}: ")
    } else {
        String::new()
    };

    let (output, command, exit_code, duration_ms) =
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(content) {
            let output_str = value
                .get("output")
                .or_else(|| value.get("stdout"))
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| content.to_owned());
            let command = value
                .get("command")
                .and_then(|v| v.as_str())
                .map(str::to_owned);
            let exit_code = value
                .get("exit_code")
                .or_else(|| value.get("exitCode"))
                .and_then(|v| v.as_i64())
                .map(|c| c as i32);
            let duration_ms = value.get("duration_ms").and_then(|v| v.as_u64());
            (output_str, command, exit_code, duration_ms)
        } else {
            (content.to_owned(), None, None, None)
        };

    let trimmed = output.trim_end();
    let output_lines: Vec<&str> = if !trimmed.is_empty() {
        trimmed.lines().collect()
    } else {
        Vec::new()
    };

    let total_lines = output_lines.len();
    let max_visible = BASH_OUTPUT_MAX_VISIBLE_LINES; // 使用常量
    let hidden = total_lines.saturating_sub(max_visible);
    let visible_lines: Vec<&str> = if hidden > 0 {
        output_lines[0..max_visible].to_vec()
    } else {
        output_lines.clone()
    };

    let mut rows = Vec::new();

    if let Some(command) = command.as_deref() {
        let command_prefix = format!("{line_prefix}$ ");
        let command_continuation = " ".repeat(text_display_width(&command_prefix));
        rows.extend(render_prefixed_wrapped_lines(
            &command_prefix,
            &command_continuation,
            command,
            wrap_width,
            TextStyle::color(oc::primary()),
            TextStyle::color(oc::primary()),
        ));
        // 通过 shell 高亮器将命令渲染为真正的代码块；
        // 输出保持独立，以便其静音/错误语义得以保留。
        rows.extend(render_code_block_lines(
            None,
            None,
            default_shell_syntax_language(),
            command,
            wrap_width,
            syntax_highlighting,
        ));
    }

    // 状态行：⎿ + 统计信息
    let status_parts = vec![
        if total_lines > 0 {
            format!("{} lines", total_lines)
        } else {
            "no output".to_string()
        },
        if let Some(ms) = duration_ms {
            if ms < 1000 {
                format!("{}ms", ms)
            } else if ms < 60000 {
                format!("{:.1}s", ms as f64 / 1000.0)
            } else {
                let secs = ms / 1000;
                let mins = secs / 60;
                let remain_secs = secs % 60;
                format!("{}m{}s", mins, remain_secs)
            }
        } else {
            String::new()
        },
    ];

    let status_text = status_parts
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");

    rows.extend(render_wrapped_lines(
        &format!("{}  ⎿  ", line_prefix),
        &" ".repeat(text_display_width(&line_prefix) + 5),
        &status_text,
        wrap_width,
        TextStyle::dim(),
    ));

    // 显示输出内容
    let output_prefix = format!("{}      ", line_prefix);
    let output_continuation = " ".repeat(text_display_width(&output_prefix));
    if visible_lines.is_empty() {
        rows.extend(render_wrapped_lines(
            &output_prefix,
            &output_continuation,
            "(empty output)",
            wrap_width,
            TextStyle::dim(),
        ));
    } else {
        let output_style = if is_error {
            TextStyle::color(TuiColor::Error)
        } else {
            TextStyle::default()
        };
        for line in &visible_lines {
            rows.extend(render_wrapped_lines(
                &output_prefix,
                &output_continuation,
                line,
                wrap_width,
                output_style.clone(),
            ));
        }
    }

    // 额外行数提示
    if hidden > 0 {
        rows.extend(render_wrapped_lines(
            &output_prefix,
            &output_continuation,
            &format!("… +{} lines (ctrl+o to expand)", hidden),
            wrap_width,
            TextStyle::dim(),
        ));
    }

    // 退出码
    if let Some(code) = exit_code {
        let style = if code == 0 {
            TextStyle::color(oc::text_muted())
        } else {
            TextStyle::color(oc::error())
        };
        rows.extend(render_wrapped_lines(
            &output_prefix,
            &output_continuation,
            &format!("exit {}", code),
            wrap_width,
            style,
        ));
    }

    rows
}

fn render_tool_result_fallback_lines(
    ts: Option<&str>,
    prefix: Option<&str>,
    name: &str,
    content: &str,
    is_error: bool,
    wrap_width: usize,
) -> Vec<UiNode> {
    let ts = ts.unwrap_or("");
    let prefix = prefix.unwrap_or("");
    let style = if is_error {
        TextStyle::color(oc::error())
    } else {
        TextStyle::color(oc::text_muted())
    };
    let (visible, hidden) = visible_head_lines(content, AUTO_COLLAPSE_VISIBLE_LINES);
    let mut rows = Vec::new();
    let head = format!("{ts}{prefix}: {name} result: ");
    let continuation = " ".repeat(text_display_width(&head));
    for (index, line) in visible.iter().enumerate() {
        let p = if index == 0 {
            &head
        } else {
            &format!("{prefix}: ")
        };
        let cont = if index == 0 {
            &continuation
        } else {
            &" ".repeat(text_display_width(&format!("{prefix}: ")))
        };
        rows.extend(render_prefixed_wrapped_lines(
            p,
            cont,
            line,
            wrap_width,
            style.clone(),
            render_terminal_output_style(line, if is_error { Some(1) } else { Some(0) }),
        ));
    }
    if rows.is_empty() {
        rows.push(UiNode::styled_text(head, style));
    }
    if hidden > 0 {
        rows.push(render_partial_notice(
            prefix,
            hidden,
            "lines hidden; expand transcript for full result",
        ));
    }
    rows
}

fn visible_head_lines(content: &str, max_lines: usize) -> (Vec<&str>, usize) {
    let lines: Vec<&str> = content.lines().collect();
    if lines.len() <= max_lines {
        (lines, 0)
    } else {
        // 省略标记占一行，所以实际内容行数是 max_lines - 1
        let content_lines = max_lines.saturating_sub(1);
        let head_count = content_lines / 2;
        let tail_count = content_lines - head_count;
        let mut visible: Vec<&str> = Vec::new();

        // 添加头部行
        visible.extend(lines[..head_count].iter());

        // 计算中间隐藏的行数
        let hidden_middle = lines.len() - head_count - tail_count;

        // 添加省略标记
        visible.push("...");

        // 添加尾部行
        visible.extend(lines[lines.len() - tail_count..].iter());

        (visible, hidden_middle)
    }
}

fn render_partial_notice(prefix: &str, hidden: usize, label: &str) -> UiNode {
    let left = if prefix.is_empty() {
        String::new()
    } else {
        format!("{prefix}: ")
    };
    UiNode::styled_text(format!("{left}... {hidden} {label}"), TextStyle::dim())
}

fn render_terminal_output_style(line: &str, exit_code: Option<i32>) -> TextStyle {
    if is_unified_diff_line(line) {
        return diff_like_style(line);
    }
    let lower = line.to_ascii_lowercase();
    if lower.contains("error")
        || lower.contains("failed")
        || lower.contains("fatal")
        || lower.contains("panic")
        || lower.contains("exception")
    {
        TextStyle::color(TuiColor::Error)
    } else if lower.contains("warning") || lower.contains("warn") {
        TextStyle::color(TuiColor::Warning)
    } else if lower.contains("success")
        || lower.contains("passed")
        || lower.contains("finished")
        || lower.contains("ok")
    {
        TextStyle::color(TuiColor::Success)
    } else if exit_code.is_some_and(|code| code != 0) {
        TextStyle::color(TuiColor::Warning)
    } else {
        TextStyle::dim()
    }
}

fn is_unified_diff_line(line: &str) -> bool {
    line.starts_with("@@")
        || line.starts_with("diff --git ")
        || line.starts_with("index ")
        || line.starts_with("+++ ")
        || line.starts_with("--- ")
        || (line.starts_with('+') && !line.starts_with("+++"))
        || (line.starts_with('-') && !line.starts_with("---"))
}

fn diff_like_style(line: &str) -> TextStyle {
    if line.starts_with("@@") {
        TextStyle::color(oc::secondary())
    } else if line.starts_with("diff --git ") || line.starts_with("index ") {
        TextStyle::color(oc::text_muted())
    } else if line.starts_with("+++ ") {
        TextStyle::color(oc::success())
    } else if line.starts_with("--- ") {
        TextStyle::color(oc::error())
    } else if line.starts_with('+') {
        TextStyle::color(oc::success())
    } else if line.starts_with('-') {
        TextStyle::color(oc::error())
    } else {
        TextStyle::color(oc::text())
    }
}

/// 将消息渲染为多行节点。
///
/// **接入状态：** 当前渲染路径不调用本函数（保留为旧的整条消息渲染实现）。
/// 如果确认不再需要，可删除本函数及其独占的辅助函数。
#[allow(dead_code)]
fn render_message_to_lines(message: &MessageItemV2, _width: usize) -> Vec<UiNode> {
    let prefix = message.role.prefix();
    let role_style = TextStyle::color(message.role.color());
    let ts = timestamp_prefix(message, true);

    match &message.block {
        MessageBlockV2::Text(text) => {
            if text_should_render_as_markdown(text) {
                return render_markdown_text_block_to_lines(
                    message.role,
                    text,
                    prefix,
                    &ts,
                    role_style,
                    message.collapsible,
                    _width,
                    true,
                );
            }
            let mut lines = Vec::new();
            for (i, line) in text.lines().enumerate() {
                let p = if i == 0 {
                    format!("{ts}{prefix}: ")
                } else {
                    format!("{prefix}: ")
                };
                lines.push(UiNode::row(vec![
                    UiNode::styled_text(p, role_style.clone()),
                    UiNode::text(line),
                ]));
            }
            if lines.is_empty() {
                lines.push(UiNode::row(vec![
                    UiNode::styled_text(format!("{ts}{prefix}: "), role_style),
                    UiNode::text(""),
                ]));
            }
            lines
        }
        MessageBlockV2::Markdown(md) => {
            let md_lines = render_markdown_v2(md);
            let mut rows: Vec<UiNode> = md_lines
                .into_iter()
                .enumerate()
                .map(|(i, line)| {
                    let p = if i == 0 {
                        format!("{ts}{prefix}: ")
                    } else {
                        format!("{prefix}: ")
                    };
                    UiNode::row(vec![
                        UiNode::styled_text(p, role_style.clone()),
                        UiNode::text(line),
                    ])
                })
                .collect();
            if message.collapsible {
                rows.insert(0, UiNode::styled_text("▾", TextStyle::dim()));
            }
            rows
        }
        MessageBlockV2::Code { language, code } => {
            render_code_block_lines(Some(&ts), Some(prefix), language, code, _width, true)
        }
        MessageBlockV2::ToolUse {
            name,
            input_summary,
            status,
        } => {
            let icon = match name.as_str() {
                "Bash" | "Shell" => oc::ICON_SHELL,
                "Read" => oc::ICON_READ,
                "Write" | "Edit" => oc::ICON_WRITE,
                "Glob" | "Grep" => oc::ICON_GLOB,
                "WebFetch" | "Fetch" => oc::ICON_WEBFETCH,
                "WebSearch" => oc::ICON_WEBSEARCH,
                _ => oc::ICON_GENERIC,
            };
            let status_style = match status {
                ToolStatus::Failed => TextStyle::color(oc::error()),
                ToolStatus::Requested => TextStyle::color(oc::warning()),
                ToolStatus::Done => TextStyle::color(oc::text_muted()),
                ToolStatus::Running => TextStyle::color(oc::text()),
            };
            let icon = if *status == ToolStatus::Running {
                oc::SPINNER_FRAMES[0]
            } else {
                icon
            };
            let description = input_summary
                .as_deref()
                .map(|value| format!(" {}", truncate_tool_input(value, TOOL_INPUT_MAX_DISPLAY)))
                .unwrap_or_default();
            vec![UiNode::styled_text(
                format!("   {icon} {name}{description}"),
                status_style,
            )]
        }
        MessageBlockV2::ToolResult {
            name,
            content,
            is_error,
            plan_dirs,
        } => {
            if !is_error && let Some(lines) = render_read_tool_result_lines(content, None, None) {
                return lines;
            }
            if !is_error
                && let Some(lines) = render_write_tool_result_lines(content, None, None, plan_dirs)
            {
                return lines;
            }
            if !is_error
                && let Some(lines) = render_task_output_tool_result_lines(content, None, None)
            {
                return lines;
            }
            render_tool_result_fallback_lines(
                Some(&ts),
                Some(prefix),
                name,
                content,
                *is_error,
                _width,
            )
        }
        MessageBlockV2::Thinking(text) => {
            let mut lines = Vec::new();
            for (i, line) in text.lines().enumerate() {
                let p = if i == 0 {
                    format!("{ts}{prefix}: ")
                } else {
                    format!("{prefix}: ")
                };
                lines.push(UiNode::styled_text(format!("{p}{line}"), TextStyle::dim()));
            }
            lines
        }
        MessageBlockV2::Error(text) => {
            // opencode 风格：✗ 错误前缀 + 红色，首行摘要
            let first_line = text.lines().next().unwrap_or(text);
            let truncated = truncate_value(first_line, 80);
            vec![UiNode::styled_text(
                format!("{ts}   ✗ {}", truncated),
                TextStyle::color(TuiColor::Error),
            )]
        }
        MessageBlockV2::Image { media_type } => {
            vec![UiNode::styled_text(
                format!("{prefix}: [image:{media_type}]"),
                TextStyle::color(oc::text_muted()),
            )]
        }
        MessageBlockV2::Attachment { filename, size } => {
            let size_str = size.map(|s| format!(" ({s} bytes)")).unwrap_or_default();
            vec![UiNode::styled_text(
                format!("{prefix}: [attachment: {filename}{size_str}]"),
                TextStyle::color(oc::text_muted()),
            )]
        }
        MessageBlockV2::AgentListingDeltaSummary { count } => vec![UiNode::styled_text(
            format!("{prefix}: {}", agent_listing_delta_summary_text(*count)),
            TextStyle::dim(),
        )],
        MessageBlockV2::CompactBoundary {
            messages_compacted,
            direction,
        } => {
            let dir_str = match direction {
                CompactDirection::UpTo => "up to this point",
                CompactDirection::FromThis => "from this point",
            };
            vec![UiNode::styled_text(
                format!("── compacted {messages_compacted} messages {dir_str} ──"),
                TextStyle::color(oc::text_muted()),
            )]
        }
        MessageBlockV2::RateLimit {
            retry_after_secs,
            message,
        } => {
            let retry = retry_after_secs
                .map(|s| format!(" (retry in {s}s)"))
                .unwrap_or_default();
            vec![UiNode::styled_text(
                format!("⚠ rate limit: {message}{retry}"),
                TextStyle::color(TuiColor::Warning),
            )]
        }
        MessageBlockV2::SystemApiError {
            error_code,
            message,
        } => {
            vec![UiNode::styled_text(
                system_api_error_text(error_code, message),
                TextStyle::color(TuiColor::Error),
            )]
        }
        MessageBlockV2::BashInput { command } => {
            render_bash_input_lines(None, command, _width, true)
        }
        MessageBlockV2::BashOutput { output, exit_code } => {
            render_bash_output_lines(None, output, *exit_code, _width)
        }
        MessageBlockV2::HookProgress { hook_name, message } => {
            if is_task_output_waiting_progress(hook_name, message) {
                message
                    .lines()
                    .map(|line| UiNode::styled_text(line.to_string(), TextStyle::dim()))
                    .collect()
            } else {
                vec![UiNode::styled_text(
                    format!("⟳ hook {hook_name}: {message}"),
                    TextStyle::color(TuiColor::AnsiCyan),
                )]
            }
        }
        MessageBlockV2::Advisor { advice } => {
            vec![UiNode::styled_text(
                format!("💡 {advice}"),
                TextStyle::color(TuiColor::AnsiYellow),
            )]
        }
        MessageBlockV2::Diff {
            file_path,
            change_type,
            lines_added,
            lines_removed,
        } => {
            let type_str = match change_type {
                DiffChangeType::Added => "added",
                DiffChangeType::Modified => "modified",
                DiffChangeType::Deleted => "deleted",
                DiffChangeType::Renamed => "renamed",
            };
            vec![UiNode::styled_text(
                format!("± {file_path} ({type_str}) +{lines_added} -{lines_removed}"),
                TextStyle::color(TuiColor::AnsiCyan),
            )]
        }
        MessageBlockV2::TaskStatus {
            task_id,
            title,
            status,
        } => {
            vec![UiNode::styled_text(
                format!("⊞ [{task_id}] {title}: {status}"),
                TextStyle::color(TuiColor::AnsiMagenta),
            )]
        }
        MessageBlockV2::UserCommand { command, args } => {
            let args_str = args.as_deref().unwrap_or("");
            vec![UiNode::styled_text(
                format!("❯ /{command} {args_str}"),
                TextStyle::color(TuiColor::AnsiCyan),
            )]
        }
        MessageBlockV2::Shutdown { reason } => vec![UiNode::styled_text(
            format!("{prefix}: ⚡ Shutdown: {reason}"),
            TextStyle::color(TuiColor::Warning),
        )],
        MessageBlockV2::PlanApproval { plan, .. } => vec![
            UiNode::styled_text(format!("{prefix}: 📋 Plan Approval"), TextStyle::bold()),
            UiNode::styled_text(plan.to_string(), TextStyle::default()),
        ],
        MessageBlockV2::TaskAssignment {
            task_id,
            title,
            assigned_to,
        } => vec![UiNode::styled_text(
            format!("{prefix}: 📋 Task assigned to {assigned_to}: {title} [{task_id}]"),
            TextStyle::color(TuiColor::Suggestion),
        )],
        MessageBlockV2::UserChannel { channel, content } => vec![
            UiNode::styled_text(
                format!("{prefix}: #{channel}"),
                TextStyle::color(TuiColor::AnsiCyan),
            ),
            UiNode::text(content),
        ],
        MessageBlockV2::UserAgentNotification {
            agent_name,
            notification,
        } => vec![UiNode::styled_text(
            format!("{prefix}: 🔔 [{agent_name}] {notification}"),
            TextStyle::color(TuiColor::Suggestion),
        )],
        MessageBlockV2::UserMemoryInput { content } => vec![UiNode::row(vec![
            UiNode::styled_text(format!("{prefix}: 🧠 "), TextStyle::default()),
            UiNode::text(content),
        ])],
        MessageBlockV2::UserPlan { plan } => vec![
            UiNode::styled_text(format!("{prefix}: 📋 Plan"), TextStyle::bold()),
            UiNode::styled_text(plan.to_string(), TextStyle::default()),
        ],
        MessageBlockV2::UserResourceUpdate {
            resource,
            update_type,
        } => vec![UiNode::styled_text(
            format!("{prefix}: 📦 Resource {update_type}: {resource}"),
            TextStyle::dim(),
        )],
        MessageBlockV2::UserTeammate { teammate, content } => vec![
            UiNode::styled_text(
                format!("{prefix}: 👤 {teammate}"),
                TextStyle::color(TuiColor::AnsiMagenta),
            ),
            UiNode::text(content),
        ],
        MessageBlockV2::AssistantRedactedThinking { .. } => {
            vec![UiNode::styled_text(
                LEGACY_REDACTED_THINKING_LABEL,
                TextStyle::color(oc::text_muted()),
            )]
        }
        MessageBlockV2::CollapsedContent {
            content_type,
            lines,
        } => vec![UiNode::styled_text(
            format!("{prefix}: ▸ {content_type} ({lines} lines collapsed)"),
            TextStyle::dim(),
        )],
        MessageBlockV2::HighlightedThinking { content } => vec![UiNode::row(vec![
            UiNode::styled_text(
                format!("{prefix}: 💭 "),
                TextStyle::color(TuiColor::AnsiCyan),
            ),
            UiNode::styled_text(content, TextStyle::color(TuiColor::AnsiCyan)),
        ])],
        MessageBlockV2::UserLocalCommandOutput { command, output } => vec![
            UiNode::styled_text(
                format!("{prefix}: $ {command}"),
                TextStyle::color(TuiColor::Suggestion),
            ),
            UiNode::text(output),
        ],
        MessageBlockV2::UserToolSuccess { tool_name, summary } => vec![UiNode::styled_text(
            format!("{prefix}: ✓ {tool_name}: {summary}"),
            TextStyle::color(TuiColor::Success),
        )],
        MessageBlockV2::UserToolError { tool_name, error } => vec![UiNode::styled_text(
            format!("{prefix}: ✗ {tool_name}: {error}"),
            TextStyle::color(TuiColor::Error),
        )],
        MessageBlockV2::UserToolReject { tool_name, reason } => {
            let r = reason.as_deref().unwrap_or("rejected");
            vec![UiNode::styled_text(
                format!("{prefix}: ⊘ {tool_name}: {r}"),
                TextStyle::color(TuiColor::Warning),
            )]
        }
        MessageBlockV2::UserToolCanceled { tool_name } => vec![UiNode::styled_text(
            format!("{prefix}: ⊘ {tool_name}: canceled"),
            TextStyle::dim(),
        )],
        MessageBlockV2::FallbackToolUseError { tool_name, error } => vec![UiNode::styled_text(
            format!(
                "{prefix}: {}",
                fallback_tool_use_error_text_for_tui(tool_name, error)
            ),
            TextStyle::color(TuiColor::Error),
        )],
        MessageBlockV2::FallbackToolUseRejected { tool_name } => vec![UiNode::styled_text(
            format!("{prefix}: ⚠ {tool_name} fallback rejected"),
            TextStyle::color(TuiColor::Warning),
        )],
        MessageBlockV2::RejectedPlan { plan } => vec![
            UiNode::styled_text(
                format!("{prefix}: ⊘ Rejected Plan"),
                TextStyle::color(TuiColor::Warning),
            ),
            UiNode::styled_text(plan.to_string(), TextStyle::default()),
        ],
        MessageBlockV2::RejectedToolUse { tool_name } => vec![UiNode::styled_text(
            format!("{prefix}: ⊘ Rejected: {tool_name}"),
            TextStyle::color(TuiColor::Warning),
        )],
        MessageBlockV2::SystemText { content } => vec![UiNode::styled_text(
            format!("{prefix}: [system] {content}"),
            TextStyle::dim(),
        )],
        MessageBlockV2::UserPrompt { prompt } => vec![UiNode::styled_text(
            format!("{prefix}: > {prompt}"),
            TextStyle::color(TuiColor::Suggestion),
        )],
        MessageBlockV2::UserImage {
            media_type,
            description,
        } => {
            let desc = description.as_deref().unwrap_or("image");
            vec![UiNode::styled_text(
                format!("{prefix}: [{media_type}] {desc}"),
                TextStyle::color(oc::text_muted()),
            )]
        }
        MessageBlockV2::ShellProgress {
            command,
            elapsed_ms,
        } => {
            let elapsed = elapsed_ms
                .map(|e| format!(" ({:.1}s)", e as f64 / 1000.0))
                .unwrap_or_default();
            vec![UiNode::styled_text(
                format!("{prefix}: ⟳ {command}{elapsed}"),
                TextStyle::color(TuiColor::AnsiCyan),
            )]
        }
        MessageBlockV2::RejectedPlanMessage { plan } => vec![
            UiNode::styled_text(
                format!("{prefix}: ⊘ Plan Rejected"),
                TextStyle::color(TuiColor::Warning),
            ),
            UiNode::styled_text(plan.to_string(), TextStyle::default()),
        ],
        MessageBlockV2::RejectedToolUseMessage {
            tool_name,
            input_summary,
            input_json,
            rejected_kind,
            structured_patch,
            original_file: _,
        } => {
            if let Some(rows) = render_write_rejected_tool_use_lines(
                WriteRejectedRenderInput {
                    tool_name,
                    input_json: input_json.as_deref(),
                    rejected_kind: rejected_kind.as_deref(),
                    structured_patch: structured_patch.as_ref(),
                },
                None,
                Some(prefix),
            ) {
                return rows;
            }
            let summary = input_summary.as_deref().unwrap_or("");
            vec![UiNode::styled_text(
                format!("{prefix}: ⊘ {tool_name} rejected{summary}"),
                TextStyle::color(TuiColor::Warning),
            )]
        }
    }
}

fn render_markdown_text_block_to_lines(
    role: MessageRoleV2,
    text: &str,
    prefix: &str,
    ts: &str,
    role_style: TextStyle,
    collapsible: bool,
    wrap_width: usize,
    syntax_highlighting: bool,
) -> Vec<UiNode> {
    let mut rows = Vec::new();
    if role == MessageRoleV2::Assistant {
        if !ts.is_empty() {
            rows.push(UiNode::styled_text(ts.to_string(), TextStyle::dim()));
        }
    } else if role != MessageRoleV2::User {
        rows.push(UiNode::styled_text(
            format!("{ts}{prefix}:"),
            role_style.clone(),
        ));
    }
    let content_width = if wrap_width == 0 {
        0
    } else if role == MessageRoleV2::User {
        wrap_width.saturating_sub(text_display_width("› ")).max(1)
    } else {
        wrap_width
    };
    let markdown_nodes = if content_width == 0 {
        crate::markdown_renderer::MarkdownRenderer::new(
            crate::markdown_renderer::MarkdownRenderOptions {
                syntax_highlighting,
                ..crate::markdown_renderer::MarkdownRenderOptions::default()
            },
        )
        .render(text)
    } else {
        render_markdown_nodes_with_width_and_syntax(text, content_width, syntax_highlighting)
    };
    if role == MessageRoleV2::User {
        rows.extend(
            markdown_nodes
                .into_iter()
                .map(|node| UiNode::row(vec![UiNode::styled_text("› ", role_style.clone()), node])),
        );
    } else {
        rows.extend(markdown_nodes);
    }
    if collapsible {
        rows.insert(0, UiNode::styled_text("▾", TextStyle::dim()));
    }
    if rows.is_empty() {
        rows.push(UiNode::text(String::new()));
    }
    rows
}

fn text_should_render_as_markdown(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains("```") {
        return true;
    }
    let mut table_like_lines = 0usize;
    for line in trimmed.lines() {
        let line = line.trim_start();
        if line.starts_with("# ")
            || line.starts_with("## ")
            || line.starts_with("### ")
            || line.starts_with("> ")
            || line.starts_with("- [ ] ")
            || line.starts_with("- [x] ")
            || line.starts_with("- ")
            || line.starts_with("* ")
        {
            return true;
        }
        if let Some(dot) = line.find(". ")
            && dot > 0
            && line[..dot].chars().all(|ch| ch.is_ascii_digit())
        {
            return true;
        }
        if line.starts_with('|') && line.ends_with('|') && line.matches('|').count() >= 2 {
            table_like_lines += 1;
        }
    }
    table_like_lines >= 2
        || (trimmed.contains("**") && trimmed.matches("**").count() >= 2)
        || (trimmed.contains('`') && trimmed.matches('`').count() >= 2)
        || (trimmed.contains("](") && trimmed.contains('[') && trimmed.contains(')'))
}

/// 提取消息文本内容（用于搜索）。
fn message_to_text(message: &MessageItemV2) -> String {
    match &message.block {
        MessageBlockV2::Text(text) => text.clone(),
        MessageBlockV2::Markdown(md) => md.clone(),
        MessageBlockV2::Code { code, .. } => code.clone(),
        MessageBlockV2::ToolUse {
            name,
            input_summary,
            ..
        } => {
            format!("{name} {}", input_summary.as_deref().unwrap_or(""))
        }
        MessageBlockV2::ToolResult { content, .. } => content.clone(),
        MessageBlockV2::Thinking(text) => text.clone(),
        MessageBlockV2::Error(text) => text.clone(),
        MessageBlockV2::BashInput { command } => command.clone(),
        MessageBlockV2::BashOutput { output, .. } => output.clone(),
        MessageBlockV2::Advisor { advice } => advice.clone(),
        MessageBlockV2::Shutdown { reason } => format!("Shutdown: {reason}"),
        MessageBlockV2::PlanApproval { plan, .. } => plan.clone(),
        MessageBlockV2::TaskAssignment {
            task_id,
            title,
            assigned_to,
        } => {
            format!("{assigned_to}: {title} [{task_id}]")
        }
        MessageBlockV2::UserChannel { channel, content } => format!("{channel}: {content}"),
        MessageBlockV2::UserAgentNotification { notification, .. } => notification.clone(),
        MessageBlockV2::UserMemoryInput { content } => content.clone(),
        MessageBlockV2::UserPlan { plan } => plan.clone(),
        MessageBlockV2::UserResourceUpdate {
            resource,
            update_type,
        } => {
            format!("{update_type}: {resource}")
        }
        MessageBlockV2::UserTeammate { teammate, content } => format!("{teammate}: {content}"),
        MessageBlockV2::AssistantRedactedThinking { .. } => String::new(),
        MessageBlockV2::CollapsedContent {
            content_type,
            lines,
        } => {
            format!("{content_type} ({lines} lines)")
        }
        MessageBlockV2::HighlightedThinking { content } => content.clone(),
        MessageBlockV2::AgentListingDeltaSummary { count } => {
            agent_listing_delta_summary_text(*count)
        }
        MessageBlockV2::UserLocalCommandOutput { command, output } => {
            format!("{command}: {output}")
        }
        MessageBlockV2::UserToolSuccess { tool_name, summary } => format!("{tool_name}: {summary}"),
        MessageBlockV2::UserToolError { tool_name, error } => format!("{tool_name}: {error}"),
        MessageBlockV2::UserToolReject { tool_name, reason } => {
            format!("{tool_name}: {}", reason.as_deref().unwrap_or("rejected"))
        }
        MessageBlockV2::UserToolCanceled { tool_name } => format!("{tool_name}: canceled"),
        MessageBlockV2::FallbackToolUseError { tool_name, error } => {
            fallback_tool_use_error_text_for_tui(tool_name, error)
        }
        MessageBlockV2::FallbackToolUseRejected { tool_name } => format!("{tool_name}: rejected"),
        MessageBlockV2::RejectedPlan { plan } => plan.clone(),
        MessageBlockV2::RejectedToolUse { tool_name } => format!("Rejected: {tool_name}"),
        MessageBlockV2::SystemText { content } => content.clone(),
        MessageBlockV2::UserPrompt { prompt } => prompt.clone(),
        MessageBlockV2::UserImage {
            media_type,
            description,
        } => {
            format!("[{media_type}] {}", description.as_deref().unwrap_or(""))
        }
        MessageBlockV2::ShellProgress { command, .. } => command.clone(),
        MessageBlockV2::RejectedPlanMessage { plan } => plan.clone(),
        MessageBlockV2::RejectedToolUseMessage { tool_name, .. } => {
            format!("Rejected: {tool_name}")
        }
        _ => String::new(),
    }
}

/// 消息分组。
#[derive(Debug, Clone)]
pub struct MessageGroup {
    /// 组内消息索引。
    pub indices: Vec<usize>,
    /// 组类型。
    pub group_type: MessageGroupType,
    /// 是否折叠。
    pub collapsed: bool,
}

/// 消息分组类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageGroupType {
    /// 连续的工具调用。
    ToolCalls,
    /// 连续的工具结果。
    ToolResults,
    /// 读取/搜索操作。
    ReadSearch,
    /// Hook 操作。
    Hooks,
}

/// 消息分组管理器。
#[derive(Debug, Clone, Default)]
pub struct MessageGroupManager {
    /// 分组列表。
    pub groups: Vec<MessageGroup>,
}

impl MessageGroupManager {
    /// 创建分组管理器。
    pub fn new() -> Self {
        Self::default()
    }

    /// 分析消息列表并生成分组。
    pub fn analyze(&mut self, messages: &[MessageItemV2]) {
        self.groups.clear();

        if messages.is_empty() {
            return;
        }

        let mut current_group: Option<(MessageGroupType, Vec<usize>)> = None;

        for (i, msg) in messages.iter().enumerate() {
            let group_type = match &msg.block {
                MessageBlockV2::ToolUse { .. } => Some(MessageGroupType::ToolCalls),
                MessageBlockV2::ToolResult { .. } => Some(MessageGroupType::ToolResults),
                MessageBlockV2::BashInput { .. } | MessageBlockV2::BashOutput { .. } => {
                    Some(MessageGroupType::ReadSearch)
                }
                MessageBlockV2::HookProgress { .. } => Some(MessageGroupType::Hooks),
                _ => None,
            };

            match (group_type, &mut current_group) {
                (Some(gt), Some((current_type, indices)))
                    if *current_type == gt && indices.len() < 10 =>
                {
                    indices.push(i);
                }
                (Some(gt), _) => {
                    // 保存当前组
                    if let Some((group_type, indices)) = current_group.take()
                        && indices.len() > 1
                    {
                        self.groups.push(MessageGroup {
                            indices,
                            group_type,
                            collapsed: false,
                        });
                    }
                    current_group = Some((gt, vec![i]));
                }
                (None, _) => {
                    // 非分组消息，保存当前组
                    if let Some((group_type, indices)) = current_group.take()
                        && indices.len() > 1
                    {
                        self.groups.push(MessageGroup {
                            indices,
                            group_type,
                            collapsed: false,
                        });
                    }
                }
            }
        }

        // 保存最后一组
        if let Some((group_type, indices)) = current_group
            && indices.len() > 1
        {
            self.groups.push(MessageGroup {
                indices,
                group_type,
                collapsed: false,
            });
        }
    }

    /// 切换分组折叠状态。
    pub fn toggle_group(&mut self, group_index: usize) {
        if let Some(group) = self.groups.get_mut(group_index) {
            group.collapsed = !group.collapsed;
        }
    }

    /// 检查消息是否在折叠的分组中。
    pub fn is_in_collapsed_group(&self, message_index: usize) -> bool {
        self.groups.iter().any(|group| {
            group.collapsed
                && group.indices.contains(&message_index)
                && group.indices[0] != message_index // 组的第一条消息总是显示
        })
    }

    /// 获取分组摘要。
    pub fn group_summary(&self, group_index: usize, _messages: &[MessageItemV2]) -> Option<String> {
        let group = self.groups.get(group_index)?;
        let count = group.indices.len();
        let type_name = match group.group_type {
            MessageGroupType::ToolCalls => "tool calls",
            MessageGroupType::ToolResults => "tool results",
            MessageGroupType::ReadSearch => "operations",
            MessageGroupType::Hooks => "hooks",
        };
        Some(format!("▸ {count} {type_name} [collapsed]"))
    }
}

/// 导出格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    /// 纯文本。
    PlainText,
    /// Markdown。
    Markdown,
    /// JSON。
    Json,
}

/// 导出选项。
#[derive(Debug, Clone)]
pub struct ExportOptions {
    /// 导出格式。
    pub format: ExportFormat,
    /// 是否包含元数据。
    pub include_metadata: bool,
    /// 是否包含时间戳。
    pub include_timestamps: bool,
    /// 最大消息数（0 表示不限制）。
    pub max_messages: usize,
}

impl ExportOptions {
    /// 创建导出选项。
    pub fn new(format: ExportFormat) -> Self {
        Self {
            format,
            include_metadata: true,
            include_timestamps: false,
            max_messages: 0,
        }
    }

    /// 纯文本导出选项。
    pub fn plain_text() -> Self {
        Self::new(ExportFormat::PlainText)
    }

    /// Markdown 导出选项。
    pub fn markdown() -> Self {
        Self::new(ExportFormat::Markdown)
    }

    /// JSON 导出选项。
    pub fn json() -> Self {
        Self::new(ExportFormat::Json)
    }
}

/// 消息导出器。
pub struct MessageExporter;

impl MessageExporter {
    /// 导出消息。
    pub fn export(messages: &[MessageItemV2], options: &ExportOptions) -> String {
        match options.format {
            ExportFormat::PlainText => Self::export_plain_text(messages, options),
            ExportFormat::Markdown => Self::export_markdown(messages, options),
            ExportFormat::Json => Self::export_json(messages, options),
        }
    }

    /// 导出为纯文本。
    fn export_plain_text(messages: &[MessageItemV2], options: &ExportOptions) -> String {
        let mut output = String::new();
        let messages = if options.max_messages > 0 {
            &messages[..messages.len().min(options.max_messages)]
        } else {
            messages
        };

        for msg in messages {
            let role = msg.role.prefix();
            let text = Self::message_to_text(msg);
            output.push_str(&format!("[{role}] {text}\n\n"));
        }

        output
    }

    /// 导出为 Markdown。
    fn export_markdown(messages: &[MessageItemV2], options: &ExportOptions) -> String {
        let mut output = String::new();
        let messages = if options.max_messages > 0 {
            &messages[..messages.len().min(options.max_messages)]
        } else {
            messages
        };

        output.push_str("# Conversation Export\n\n");

        for msg in messages {
            let role = msg.role.prefix();
            let text = Self::message_to_text(msg);

            match msg.role {
                MessageRoleV2::User => {
                    output.push_str(&format!("## User\n\n{text}\n\n"));
                }
                MessageRoleV2::Assistant => {
                    output.push_str(&format!("## Assistant\n\n{text}\n\n"));
                }
                MessageRoleV2::Tool => {
                    output.push_str(&format!("### Tool: {text}\n\n"));
                }
                _ => {
                    output.push_str(&format!("**{role}:** {text}\n\n"));
                }
            }
        }

        output
    }

    /// 导出为 JSON。
    fn export_json(messages: &[MessageItemV2], options: &ExportOptions) -> String {
        let messages = if options.max_messages > 0 {
            &messages[..messages.len().min(options.max_messages)]
        } else {
            messages
        };

        let mut json_messages = Vec::new();
        for msg in messages {
            let text = Self::message_to_text(msg);
            json_messages.push(format!(
                r#"  {{"role": "{}", "content": "{}"}}"#,
                msg.role.prefix(),
                text.replace('"', "\\\"").replace('\n', "\\n")
            ));
        }

        format!("[\n{}\n]", json_messages.join(",\n"))
    }

    /// 提取消息文本。
    fn message_to_text(message: &MessageItemV2) -> String {
        match &message.block {
            MessageBlockV2::Text(text) => text.clone(),
            MessageBlockV2::Markdown(md) => md.clone(),
            MessageBlockV2::Code { code, .. } => code.clone(),
            MessageBlockV2::ToolUse {
                name,
                input_summary,
                ..
            } => format!("{name} {}", input_summary.as_deref().unwrap_or("")),
            MessageBlockV2::ToolResult { content, .. } => content.clone(),
            MessageBlockV2::Thinking(text) => format!("[thinking] {text}"),
            MessageBlockV2::Error(text) => format!("[error] {text}"),
            MessageBlockV2::BashInput { command } => format!("$ {command}"),
            MessageBlockV2::BashOutput { output, .. } => output.clone(),
            MessageBlockV2::Advisor { advice } => advice.clone(),
            MessageBlockV2::UserToolSuccess { tool_name, summary } => {
                format!("{tool_name}: {summary}")
            }
            MessageBlockV2::UserToolError { tool_name, error } => format!("{tool_name}: {error}"),
            MessageBlockV2::UserToolReject { tool_name, reason } => {
                format!("{tool_name}: {}", reason.as_deref().unwrap_or("rejected"))
            }
            MessageBlockV2::UserToolCanceled { tool_name } => format!("{tool_name}: canceled"),
            MessageBlockV2::FallbackToolUseError { tool_name, error } => {
                fallback_tool_use_error_text_for_tui(tool_name, error)
            }
            MessageBlockV2::FallbackToolUseRejected { tool_name } => {
                format!("{tool_name}: rejected")
            }
            MessageBlockV2::RejectedPlan { plan } => plan.clone(),
            MessageBlockV2::RejectedToolUse { tool_name } => format!("Rejected: {tool_name}"),
            MessageBlockV2::SystemText { content } => content.clone(),
            MessageBlockV2::UserPrompt { prompt } => prompt.clone(),
            MessageBlockV2::UserImage {
                media_type,
                description,
            } => {
                format!("[{media_type}] {}", description.as_deref().unwrap_or(""))
            }
            MessageBlockV2::ShellProgress { command, .. } => command.clone(),
            MessageBlockV2::RejectedPlanMessage { plan } => plan.clone(),
            MessageBlockV2::RejectedToolUseMessage { tool_name, .. } => {
                format!("Rejected: {tool_name}")
            }
            MessageBlockV2::UserLocalCommandOutput { command, output } => {
                format!("{command}: {output}")
            }
            MessageBlockV2::Shutdown { reason } => format!("Shutdown: {reason}"),
            MessageBlockV2::PlanApproval { plan, .. } => plan.clone(),
            MessageBlockV2::TaskAssignment {
                task_id,
                title,
                assigned_to,
            } => {
                format!("{assigned_to}: {title} [{task_id}]")
            }
            MessageBlockV2::UserChannel { channel, content } => format!("{channel}: {content}"),
            MessageBlockV2::UserAgentNotification { notification, .. } => notification.clone(),
            MessageBlockV2::UserMemoryInput { content } => content.clone(),
            MessageBlockV2::UserPlan { plan } => plan.clone(),
            MessageBlockV2::UserResourceUpdate {
                resource,
                update_type,
            } => {
                format!("{update_type}: {resource}")
            }
            MessageBlockV2::UserTeammate { teammate, content } => format!("{teammate}: {content}"),
            MessageBlockV2::AssistantRedactedThinking { .. } => String::new(),
            MessageBlockV2::CollapsedContent {
                content_type,
                lines,
            } => {
                format!("{content_type} ({lines} lines)")
            }
            MessageBlockV2::HighlightedThinking { content } => content.clone(),
            _ => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn expanded_tool_without_input_renders_result_and_markdown() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut message = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolUse {
                name: "Read".into(),
                input_summary: None,
                status: ToolStatus::Done,
            },
        )
        .tool_call("read-markdown", "{}");
        message.tool_input = None;
        message.finish_tool_call(serde_json::json!({"file":{"filePath":"notes.md","content":"# Heading\n\n**Rendered body**\n\n- 中文内容"}}).to_string(), false);
        message.toggle_collapse();
        let rows = render_message_v2_to_lines(&message, false, 36);
        let text = rows
            .iter()
            .map(crate::renderer::render_node_to_plain_text)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            text.contains("Heading") && text.contains("Rendered body"),
            "{text}"
        );
        assert!(!text.contains("**Rendered body**"), "{text}");
        assert!(!text.contains("Input"), "{text}");
        assert!(
            rows.iter().all(|row| message_node_width(row) <= 36),
            "{text}"
        );
    }

    #[test]
    fn expanded_code_preserves_indentation_and_wraps_cjk_with_or_without_highlighting() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        for syntax in [true, false] {
            let source = "    if ready {\r\n\tprint(\"中文内容内容内容内容\");\r\n    }";
            let rows =
                render_code_lines_with_highlighting_policy(source, "rust", "     ", 24, syntax);
            let text = rows
                .iter()
                .map(crate::renderer::render_node_to_plain_text)
                .collect::<Vec<_>>();
            assert!(text[0].starts_with("         if ready"), "{text:?}");
            assert!(
                rows.iter().all(|row| message_node_width(row) <= 24),
                "{text:?}"
            );
            assert!(
                text.iter()
                    .all(|line| !line.contains('\r') && !line.contains('\t'))
            );
            let source_text = text
                .iter()
                .map(|line| line.strip_prefix("     ").unwrap())
                .collect::<String>();
            assert!(
                source_text.contains("print(\"中文内容内容内容内容\");"),
                "{source_text}"
            );
        }
    }

    #[test]
    fn message_role_prefixes() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(MessageRoleV2::User.prefix(), "user");
        assert_eq!(MessageRoleV2::Assistant.prefix(), "assistant");
        assert_eq!(MessageRoleV2::Tool.prefix(), "tool");
        assert_eq!(MessageRoleV2::Error.prefix(), "error");
    }

    #[test]
    fn tool_status_texts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(ToolStatus::Requested.as_str(), "requested");
        assert_eq!(ToolStatus::Running.as_str(), "running");
        assert_eq!(ToolStatus::Done.as_str(), "done");
        assert_eq!(ToolStatus::Failed.as_str(), "failed");
    }

    #[test]
    fn user_message_background_lines_fill_the_transcript_width() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        for text in [
            "a short question",
            "Question with **styled content** that wraps precisely",
        ] {
            let message =
                MessageItemV2::new(MessageRoleV2::User, MessageBlockV2::Text(text.to_string()));
            let lines = render_message_v2_to_lines(&message, false, 24);
            assert!(!lines.is_empty());
            assert!(
                lines.iter().all(|line| message_node_width(line) == 24),
                "user background did not fill width for {text:?}"
            );
        }
    }

    #[test]
    fn one_tool_entry_toggles_full_details_and_collapsed() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut message = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolUse {
                name: "Bash".to_string(),
                input_summary: Some("echo...".to_string()),
                status: ToolStatus::Running,
            },
        )
        .tool_call("tool-1", r#"{"command":"echo complete-command"}"#);
        message.finish_tool_call("line 1\nline 2\nline 3\nline 4\nline 5\nline 6", false);

        let collapsed = crate::renderer::render_node_to_plain_text(
            &render_message_v2_with_timestamps(&message, false, 80),
        );
        assert!(collapsed.contains('▸'));
        assert!(collapsed.contains("echo complete-command"), "{collapsed}");
        assert!(!collapsed.contains("line 1"));

        message.toggle_collapse();
        let full = crate::renderer::render_node_to_plain_text(&render_message_v2_with_timestamps(
            &message, false, 80,
        ));
        assert!(full.contains("line 6"), "{full}");

        message.toggle_collapse();
        assert_eq!(message.tool_expansion, ToolExpansion::Collapsed);
        assert!(message.collapsed);
    }

    #[test]
    fn toggling_tool_at_visible_row_preserves_viewport_anchor() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(6).unwrap();
        state.set_viewport_width(60);
        for index in 0..8 {
            state.push(MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Text(format!("before {index}")),
            ));
        }
        state.push(
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "Bash".to_string(),
                    input_summary: None,
                    status: ToolStatus::Done,
                },
            )
            .tool_call("anchor-tool", r#"{"command":"echo anchor"}"#),
        );
        state
            .messages
            .last_mut()
            .unwrap()
            .finish_tool_call("one\ntwo\nthree\nfour\nfive\nsix", false);
        for index in 0..6 {
            state.push(MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Text(format!("after {index}")),
            ));
        }
        state.auto_scroll = false;
        let summary_absolute = state
            .rendered_transcript_lines()
            .iter()
            .position(|line| line.text.contains("echo anchor"))
            .unwrap();
        state.offset = summary_absolute.saturating_sub(2);

        state.toggle_collapse_at_visible_row(2).unwrap();
        let anchored = state.rendered_transcript_lines();
        assert!(anchored[state.offset + 2].text.contains("Bash"));
        assert!(!state.auto_scroll);
    }

    #[test]
    fn completed_thinking_remains_independently_collapsible() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.set_viewport_width(60);
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("question".to_string()),
        ));
        state.push(
            MessageItemV2::new(
                MessageRoleV2::Thinking,
                MessageBlockV2::Thinking("reasoning body".to_string()),
            )
            .collapsible()
            .completed_thinking(),
        );

        let lines = state.rendered_transcript_lines();
        let question = lines
            .iter()
            .position(|line| line.text.contains("question"))
            .unwrap();
        let thought = lines
            .iter()
            .position(|line| line.text.contains("Thought"))
            .unwrap();
        assert!(question < thought);
        let thought_index = lines[thought].message_index;
        state.toggle_collapse(thought_index);
        let collapsed = state.rendered_transcript_lines();
        assert!(
            collapsed
                .iter()
                .any(|line| line.text.contains("Thought · complete"))
        );
        assert!(collapsed.iter().any(|line| line.text.contains("question")));
        assert!(
            !collapsed
                .iter()
                .any(|line| line.text.contains("reasoning body"))
        );
    }

    #[test]
    fn messages_state_push_and_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(3).unwrap();
        for i in 0..5 {
            state.push(MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text(format!("msg {i}")),
            ));
        }
        assert_eq!(state.messages.len(), 5);
        assert_eq!(state.offset, usize::MAX);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());
        assert!(!output.contains("msg 0"));
        assert!(output.contains("msg 4"));
    }

    #[test]
    fn messages_state_manual_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(2).unwrap();
        state.auto_scroll = false;
        for i in 0..5 {
            state.push(MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text(format!("msg {i}")),
            ));
        }
        assert_eq!(state.offset, 0);
        state.scroll_down();
        assert_eq!(state.offset, 1);
        state.scroll_up();
        assert_eq!(state.offset, 0);
    }

    #[test]
    fn messages_state_bulk_scroll_clamps_at_both_ends() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(2).unwrap();
        state.auto_scroll = false;
        for i in 0..8 {
            state.push(MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text(format!("msg {i}")),
            ));
        }

        state.scroll_down_by(4);
        assert_eq!(state.offset, 4);
        state.scroll_down_by(usize::MAX);
        let bottom = state.offset;
        assert_eq!(bottom, state.finite_scroll_max());

        state.scroll_up_by(3);
        assert_eq!(state.offset, bottom - 3);
        state.scroll_up_by(usize::MAX);
        assert_eq!(state.offset, 0);
    }

    #[test]
    fn messages_render_snapshot() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text("hi there".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolUse {
                name: "read".to_string(),
                input_summary: Some("file.rs".to_string()),
                status: ToolStatus::Done,
            },
        ));
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 12).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());
        // opencode 风格：用户消息左边框 ┃ + 内容
        assert!(
            output.contains("› hello"),
            "expected user marker in: {output}"
        );
        assert!(output.contains("hello"));
        // Assistant 消息不再显示前缀，直接显示内容
        assert!(output.contains("hi there"));
        assert!(!output.contains("assistant: hi there"));
    }

    #[test]
    fn messages_render_tail_window_skips_old_history_when_auto_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(4).unwrap();
        for i in 0..200 {
            state.push(MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Text(format!("old message {i}")),
            ));
        }
        state.push(MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text("latest line a\nlatest line b\nlatest line c".to_string()),
        ));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(!output.contains("old message 0"));
        assert!(output.contains("latest line b"));
        assert!(output.contains("latest line c"));
        assert!(!output.contains("[tail"));
        if let UiNode::Box { children, .. } = state.render_tail_window() {
            assert!(children.len() <= state.visible_rows);
        } else {
            panic!("tail window must be a column");
        }
    }

    #[test]
    fn user_markdown_reflows_inside_the_border_budget() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let message = MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text(
                "# 标题\n\n- 😀\u{200d}💻e\u{301}https://example.com/a-very-long-token".to_string(),
            ),
        );
        let node = render_message_v2_with_timestamps(&message, false, 14);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(14, 100).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&node);

        assert!(output.lines().all(|line| text_display_width(line) <= 14));
        assert!(output.lines().all(|line| line.starts_with("› ")));
        let compact = output
            .lines()
            .map(|line| line.strip_prefix("› ").unwrap_or(line))
            .collect::<String>();
        assert!(compact.contains("标题"));
        assert!(compact.contains("https://example.com/a-very-long-token"));
    }

    #[test]
    fn markdown_reflow_expands_when_viewport_narrows() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let message = MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text(
                "# 计划\n\n- 中文😀\u{200d}💻e\u{301}和很长的连续内容需要自动换行".to_string(),
            ),
        );
        let narrow = render_message_v2_with_timestamps(&message, false, 12);
        let wide = render_message_v2_with_timestamps(&message, false, 40);
        let narrow_renderer = crate::Renderer::new(
            crate::Viewport::new(12, 100).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let wide_renderer = crate::Renderer::new(
            crate::Viewport::new(40, 100).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let narrow_output = narrow_renderer.render(&narrow);
        let wide_output = wide_renderer.render(&wide);

        assert!(
            narrow_output
                .lines()
                .all(|line| text_display_width(line) <= 12)
        );
        assert!(narrow_output.lines().count() > wide_output.lines().count());
        assert!(
            narrow_output
                .replace('\n', "")
                .contains("很长的连续内容需要自动换行")
        );
    }

    #[test]
    fn write_create_tool_result_renders_ts_style_summary_and_preview() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = (1..=12)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let result = serde_json::json!({
            "type": "create",
            "filePath": "src/main.rs",
            "content": content,
            "structuredPatch": [],
            "originalFile": null
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_write".to_string(),
                content: result,
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 30).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Create(src/main.rs)"));
        assert!(output.contains("Added 12 lines"));
        assert!(output.contains("+line 1"));
        assert!(output.contains("... +7 more lines"));
        assert!(!output.contains("\"structuredPatch\""));
        assert!(!output.contains("toolu_write result"));
    }

    #[test]
    fn write_update_tool_result_renders_structured_patch_lines() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let result = serde_json::json!({
            "type": "update",
            "filePath": "src/main.rs",
            "content": "new",
            "structuredPatch": [
                {
                    "oldStart": 1,
                    "oldLines": 1,
                    "newStart": 1,
                    "newLines": 1,
                    "lines": ["-old", "+new"]
                }
            ],
            "originalFile": "old"
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_write".to_string(),
                content: result,
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Update(src/main.rs)"));
        assert!(output.contains("-old"));
        assert!(output.contains("+new"));
        assert!(!output.contains("\"originalFile\""));
    }

    #[test]
    fn assistant_markdown_renders_structured_blocks_and_code_without_fences() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Markdown(
                "# Plan\n\n- inspect\n- patch\n\n```rust\nfn main() {}\n```".to_string(),
            ),
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Plan"));
        assert!(output.contains("inspect"));
        assert!(output.contains("fn main() {}"));
        assert!(!output.contains("```"));
    }

    #[test]
    fn assistant_text_with_markdown_renders_structured_blocks_and_code_without_fences() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text("# Answer\n\n- item\n\n```rust\nfn main() {}\n```".to_string()),
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Answer"));
        assert!(output.contains("item"));
        assert!(output.contains("fn main() {}"));
        assert!(!output.contains("```"));
    }

    #[test]
    fn read_text_tool_result_renders_ts_style_line_summary() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let result = serde_json::json!({
            "type": "text",
            "file": {
                "filePath": "src/main.rs",
                "content": "one\ntwo\n",
                "numLines": 2,
                "startLine": 1,
                "totalLines": 2
            }
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_read".to_string(),
                content: result,
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Read 2 lines"));
        assert!(!output.contains("\"numLines\""));
        assert!(!output.contains("toolu_read result"));
    }

    #[test]
    fn read_media_tool_results_render_ts_style_size_summaries() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let image = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_image".to_string(),
                content: serde_json::json!({
                    "type": "image",
                    "file": {
                        "filePath": "assets/logo.png",
                        "type": "image/png",
                        "originalSize": 1536
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let pdf = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_pdf".to_string(),
                content: serde_json::json!({
                    "type": "pdf",
                    "file": {
                        "filePath": "docs/spec.pdf",
                        "originalSize": 1048576
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let parts = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_parts".to_string(),
                content: serde_json::json!({
                    "type": "parts",
                    "file": {
                        "filePath": "docs/spec.pdf",
                        "count": 2,
                        "originalSize": 2048
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );

        let output = renderer.render(&UiNode::column(vec![
            render_message_v2(&image),
            render_message_v2(&pdf),
            render_message_v2(&parts),
        ]));

        assert!(output.contains("Read image (1.5KB)"));
        assert!(output.contains("Read PDF (1MB)"));
        assert!(output.contains("Read 2 pages (2KB)"));
        assert!(!output.contains("toolu_image result"));
    }

    #[test]
    fn read_notebook_and_unchanged_tool_results_render_ts_style_summaries() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let notebook = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_notebook".to_string(),
                content: serde_json::json!({
                    "type": "notebook",
                    "file": {
                        "filePath": "analysis.ipynb",
                        "cells": [{ "cell_type": "markdown" }]
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let empty_notebook = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_empty_notebook".to_string(),
                content: serde_json::json!({
                    "type": "notebook",
                    "file": {
                        "filePath": "empty.ipynb",
                        "cells": []
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let notebook_without_cells = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_notebook_without_cells".to_string(),
                content: serde_json::json!({
                    "type": "notebook",
                    "file": {
                        "filePath": "missing-cells.ipynb"
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let unchanged = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_unchanged".to_string(),
                content: serde_json::json!({
                    "type": "file_unchanged",
                    "file": {}
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );

        let output = renderer.render(&UiNode::column(vec![
            render_message_v2(&notebook),
            render_message_v2(&empty_notebook),
            render_message_v2(&notebook_without_cells),
            render_message_v2(&unchanged),
        ]));

        assert!(output.contains("Read 1 cell"));
        assert_eq!(output.matches("No cells found in notebook").count(), 2);
        assert!(output.contains("Unchanged since last read"));
        assert!(!output.contains("toolu_notebook result"));
        assert!(!output.contains("toolu_notebook_without_cells result"));
    }

    #[test]
    fn task_output_tool_result_renders_ts_style_task_summaries() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(120, 16).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let no_task = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_task_output_timeout".to_string(),
                content: serde_json::json!({
                    "retrieval_status": "timeout",
                    "task": null
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let local_agent = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_task_output_agent".to_string(),
                content: serde_json::json!({
                    "retrieval_status": "success",
                    "task": {
                        "task_id": "agent-1",
                        "task_type": "local_agent",
                        "status": "completed",
                        "description": "Review migration",
                        "output": "line one\nline two",
                        "result": "line one\nline two"
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let running_agent = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_task_output_running".to_string(),
                content: serde_json::json!({
                    "retrieval_status": "not_ready",
                    "task": {
                        "task_id": "agent-2",
                        "task_type": "local_agent",
                        "status": "running",
                        "description": "Still working",
                        "output": ""
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let remote_agent = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_task_output_remote".to_string(),
                content: serde_json::json!({
                    "retrieval_status": "success",
                    "task": {
                        "task_id": "remote-1",
                        "task_type": "remote_agent",
                        "status": "completed",
                        "description": "Remote audit",
                        "output": "remote details hidden until expanded"
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );

        let output = renderer.render(&UiNode::column(vec![
            render_message_v2(&no_task),
            render_message_v2(&local_agent),
            render_message_v2(&running_agent),
            render_message_v2(&remote_agent),
        ]));

        assert!(output.contains("No task output available"));
        assert!(output.contains("Read output (Ctrl+O to expand)"));
        assert!(!output.contains("Review migration (2 lines)"));
        assert!(!output.contains("line one"));
        assert!(output.contains("Task is still running…"));
        assert!(output.contains("Remote audit [completed]"));
        assert!(output.contains("(Ctrl+O to expand)"));
        assert!(!output.contains("toolu_task_output_agent result"));
        assert!(!output.contains("\"retrieval_status\""));
        assert!(!output.contains("remote details hidden until expanded"));
    }

    #[test]
    fn task_output_local_bash_result_reuses_ts_shell_result_display_rules() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(120, 20).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let bash_with_stderr = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_task_output_bash".to_string(),
                content: serde_json::json!({
                    "retrieval_status": "success",
                    "task": {
                        "task_id": "bash-1",
                        "task_type": "local_bash",
                        "status": "completed",
                        "description": "Run shell",
                        "output": "stdout line\n",
                        "error": "first stderr\n<sandbox_violations>hidden sandbox detail</sandbox_violations>\nShell cwd was reset to D:\\repo",
                        "exitCode": 0
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let bash_empty = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_task_output_bash_empty".to_string(),
                content: serde_json::json!({
                    "retrieval_status": "success",
                    "task": {
                        "task_id": "bash-2",
                        "task_type": "local_bash",
                        "status": "completed",
                        "description": "No output",
                        "output": "",
                        "exitCode": 0
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let bash_image = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_task_output_bash_image".to_string(),
                content: serde_json::json!({
                    "retrieval_status": "success",
                    "task": {
                        "task_id": "bash-3",
                        "task_type": "local_bash",
                        "status": "completed",
                        "description": "Image output",
                        "output": "data:image/png;base64,aW1n",
                        "exitCode": 0
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let bash_nonzero_empty = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_task_output_bash_nonzero".to_string(),
                content: serde_json::json!({
                    "retrieval_status": "success",
                    "task": {
                        "task_id": "bash-4",
                        "task_type": "local_bash",
                        "status": "failed",
                        "description": "Failed",
                        "output": "",
                        "exitCode": 2
                    }
                })
                .to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );

        let output = renderer.render(&UiNode::column(vec![
            render_message_v2(&bash_with_stderr),
            render_message_v2(&bash_empty),
            render_message_v2(&bash_image),
            render_message_v2(&bash_nonzero_empty),
        ]));

        assert!(output.contains("stdout line"));
        assert!(output.contains("first stderr"));
        assert!(output.contains("Shell cwd was reset to D:\\repo"));
        assert!(output.contains("(No output)"));
        assert!(output.contains("[Image data detected and sent to Poem]"));
        assert!(output.contains("Exit code 2"));
        assert!(!output.contains("<sandbox_violations>"));
        assert!(!output.contains("hidden sandbox detail"));
        assert!(!output.contains("toolu_task_output_bash result"));
        assert!(!output.contains("\"task_type\""));
    }

    #[test]
    fn task_output_waiting_progress_renders_without_generic_hook_prefix_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::HookProgress {
                hook_name: "tool".to_string(),
                message: "  Review migration\n     Waiting for task (esc to give additional instructions)"
                    .to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(120, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Review migration"));
        assert!(output.contains("Waiting for task (esc to give additional instructions)"));
        assert!(!output.contains("hook tool"));
    }

    #[test]
    fn write_plan_create_tool_result_renders_preview_hint_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let result = serde_json::json!({
            "type": "create",
            "filePath": "plans/current.md",
            "content": "1. Patch\n2. Verify",
            "structuredPatch": [],
            "originalFile": null
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "toolu_write_plan".to_string(),
                content: result,
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("/plan to preview"));
        assert!(!output.contains("Wrote 2 lines"));
        assert!(!output.contains("1. Patch"));
    }

    #[test]
    fn write_plan_tool_result_uses_configured_plan_dirs_when_present() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let ordinary_plans_result = serde_json::json!({
            "type": "create",
            "filePath": "plans/current.md",
            "content": "ordinary",
            "structuredPatch": [],
            "originalFile": null
        })
        .to_string();
        let configured_plan_result = serde_json::json!({
            "type": "create",
            "filePath": "team-plans/current.md",
            "content": "configured",
            "structuredPatch": [],
            "originalFile": null
        })
        .to_string();
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let ordinary_output = renderer.render(&UiNode::column(vec![render_message_v2(
            &MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolResult {
                    name: "toolu_write_plan".to_string(),
                    content: ordinary_plans_result,
                    is_error: false,
                    plan_dirs: vec!["team-plans".to_string()],
                },
            ),
        )]));
        let configured_output = renderer.render(&UiNode::column(vec![render_message_v2(
            &MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolResult {
                    name: "toolu_write_plan".to_string(),
                    content: configured_plan_result,
                    is_error: false,
                    plan_dirs: vec!["team-plans".to_string()],
                },
            ),
        )]));

        assert!(ordinary_output.contains("Create(plans/current.md)"));
        assert!(ordinary_output.contains("Added 1 lines"));
        assert!(!ordinary_output.contains("/plan to preview"));
        assert!(configured_output.contains("/plan to preview"));
        assert!(!configured_output.contains("Wrote 1 lines"));
    }

    #[test]
    fn messages_collapsible() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut msg = MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Code {
                language: "rust".to_string(),
                code: "fn main() {}".to_string(),
            },
        )
        .collapsible();
        assert!(msg.collapsible);
        assert!(!msg.collapsed);
        msg.toggle_collapse();
        assert!(msg.collapsed);
    }

    #[test]
    fn messages_cancel() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(5).unwrap();
        state.cancelled = true;
        assert!(state.render().is_err());
    }

    #[test]
    fn messages_rejects_zero_rows() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(MessagesStateV2::new(0).is_err());
    }

    #[test]
    fn markdown_v2_code_blocks() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let md = "text\n```rust\nfn main() {}\n```\nmore";
        let lines = render_markdown_v2(md);
        assert!(lines.contains(&"╭─ rust ─╮".to_string()));
        assert!(lines.contains(&"│ fn main() {}".to_string()));
        assert!(lines.contains(&"╰─ end ─╯".to_string()));
    }

    #[test]
    fn markdown_v2_headers() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let md = "# Title\n## Subtitle\n### Section";
        let lines = render_markdown_v2(md);
        assert!(lines.contains(&"▸ TITLE".to_string()));
        assert!(lines.contains(&"▸ SUBTITLE".to_string()));
        assert!(lines.contains(&"▸ SECTION".to_string()));
    }

    #[test]
    fn markdown_v2_lists() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let md = "- item1\n- item2\n* item3";
        let lines = render_markdown_v2(md);
        assert!(lines.iter().any(|l| l.contains("• item1")));
        assert!(lines.iter().any(|l| l.contains("• item2")));
        assert!(lines.iter().any(|l| l.contains("• item3")));
    }

    #[test]
    fn message_error_block() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Error,
            MessageBlockV2::Error("something went wrong".to_string()),
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));
        // opencode 风格：✗ 错误前缀
        assert!(output.contains("✗"), "expected ✗ error icon in: {output}");
        assert!(output.contains("something went wrong"));
    }

    #[test]
    fn write_fallback_tool_use_error_renders_ts_error_summary() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::FallbackToolUseError {
                tool_name: "Write".to_string(),
                error: "<tool_use_error>stale file</tool_use_error>".to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Error writing file"));
        assert!(!output.contains("tool_use_error"));
        assert!(!output.contains("stale file"));
        assert_eq!(message_to_text(&msg), "Error writing file");
    }

    #[test]
    fn edit_fallback_tool_use_error_renders_read_first_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::FallbackToolUseError {
                tool_name: "Edit".to_string(),
                error: "<tool_use_error>File has not been read yet. Read it first before writing to it.</tool_use_error>".to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("File must be read first"));
        assert!(!output.contains("tool_use_error"));
        assert!(!output.contains("Read it first"));
        assert_eq!(message_to_text(&msg), "File must be read first");
    }

    #[test]
    fn edit_fallback_tool_use_error_renders_file_not_found_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::FallbackToolUseError {
                tool_name: "Edit".to_string(),
                error: "<tool_use_error>File does not exist. Note: your current working directory is D:\\repo.</tool_use_error>".to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("File not found"));
        assert!(!output.contains("current working directory"));
        assert_eq!(message_to_text(&msg), "File not found");
    }

    #[test]
    fn edit_fallback_tool_use_error_renders_generic_edit_error_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::FallbackToolUseError {
                tool_name: "MultiEdit".to_string(),
                error: "<tool_use_error>old_string not found</tool_use_error>".to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Error editing file"));
        assert!(!output.contains("old_string not found"));
        assert_eq!(message_to_text(&msg), "Error editing file");
    }

    #[test]
    fn read_fallback_tool_use_error_renders_file_not_found_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::FallbackToolUseError {
                tool_name: "Read".to_string(),
                error: "File does not exist. Note: your current working directory is D:\\repo."
                    .to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("File not found"));
        assert!(!output.contains("current working directory"));
        assert_eq!(message_to_text(&msg), "File not found");
    }

    #[test]
    fn read_fallback_tool_use_error_renders_generic_read_error_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::FallbackToolUseError {
                tool_name: "Read".to_string(),
                error: "<tool_use_error>permission denied</tool_use_error>".to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Error reading file"));
        assert!(!output.contains("permission denied"));
        assert!(!output.contains("tool_use_error"));
        assert_eq!(message_to_text(&msg), "Error reading file");
    }

    #[test]
    fn write_rejected_tool_use_renders_ts_style_create_preview() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = (1..=12)
            .map(|line| format!("line {line}"))
            .collect::<Vec<_>>()
            .join("\n");
        let input_json = serde_json::json!({
            "file_path": "src/main.rs",
            "content": content
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::RejectedToolUseMessage {
                tool_name: "Write".to_string(),
                input_summary: Some("src/main.rs".to_string()),
                input_json: Some(input_json),
                rejected_kind: Some("create".to_string()),
                structured_patch: None,
                original_file: None,
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 14).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("User rejected write to src/main.rs"));
        assert!(output.contains("line 1"));
        assert!(output.contains("line 10"));
        assert!(output.contains("... +2 lines"));
        assert!(!output.contains("\"content\""));
        assert!(!output.contains("⊘ Write rejected"));
    }

    #[test]
    fn write_rejected_tool_use_renders_ts_style_update_diff() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let input_json = serde_json::json!({
            "file_path": "src/main.rs",
            "content": "new\n"
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::RejectedToolUseMessage {
                tool_name: "Write".to_string(),
                input_summary: Some("src/main.rs".to_string()),
                input_json: Some(input_json),
                rejected_kind: Some("update".to_string()),
                structured_patch: Some(serde_json::json!([
                    {
                        "oldStart": 1,
                        "oldLines": 1,
                        "newStart": 1,
                        "newLines": 1,
                        "lines": ["-old", "+new"]
                    }
                ])),
                original_file: Some("old\n".to_string()),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("User rejected update to src/main.rs"));
        assert!(output.contains("-old"));
        assert!(output.contains("+new"));
        assert!(!output.contains("User rejected write"));
        assert!(!output.contains("\"structuredPatch\""));
    }

    #[test]
    fn write_rejected_tool_use_error_renders_no_changes_like_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let input_json = serde_json::json!({
            "file_path": "src/main.rs",
            "content": "new\n"
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::RejectedToolUseMessage {
                tool_name: "Write".to_string(),
                input_summary: Some("src/main.rs".to_string()),
                input_json: Some(input_json),
                rejected_kind: Some("error".to_string()),
                structured_patch: None,
                original_file: None,
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("(No changes)"));
        assert!(!output.contains("User rejected write"));
        assert!(!output.contains("User rejected update"));
    }

    #[test]
    fn edit_rejected_create_renders_ts_style_new_string_preview() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let input_json = serde_json::json!({
            "file_path": "src/new.rs",
            "old_string": "",
            "new_string": "one\ntwo\n"
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::RejectedToolUseMessage {
                tool_name: "Create".to_string(),
                input_summary: Some("src/new.rs".to_string()),
                input_json: Some(input_json),
                rejected_kind: Some("edit_create".to_string()),
                structured_patch: None,
                original_file: None,
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("User rejected write to src/new.rs"));
        assert!(output.contains("one"));
        assert!(output.contains("two"));
        assert!(!output.contains("\"new_string\""));
        assert!(!output.contains("⊘ Create rejected"));
    }

    #[test]
    fn edit_rejected_update_renders_ts_style_diff() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let input_json = serde_json::json!({
            "file_path": "src/main.rs",
            "old_string": "old\n",
            "new_string": "new\n"
        })
        .to_string();
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::RejectedToolUseMessage {
                tool_name: "Update".to_string(),
                input_summary: Some("src/main.rs".to_string()),
                input_json: Some(input_json),
                rejected_kind: Some("edit_update".to_string()),
                structured_patch: Some(serde_json::json!([{
                    "oldStart": 1,
                    "oldLines": 1,
                    "newStart": 1,
                    "newLines": 1,
                    "lines": ["-old", "+new"]
                }])),
                original_file: Some("old\n".to_string()),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("User rejected update to src/main.rs"));
        assert!(output.contains("-old"));
        assert!(output.contains("+new"));
        assert!(!output.contains("\"old_string\""));
        assert!(!output.contains("⊘ Update rejected"));
    }

    #[test]
    fn non_write_fallback_tool_use_error_keeps_fallback_detail() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::FallbackToolUseError {
                tool_name: "Brief".to_string(),
                error: "<tool_use_error>missing</tool_use_error>".to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(output.contains("Brief fallback error"));
        assert!(output.contains("missing"));
    }

    #[test]
    fn message_attachment() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Attachment {
                filename: "image.png".to_string(),
                size: Some(1024),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));
        assert!(output.contains("image.png"));
        assert!(output.contains("1024 bytes"));
    }

    #[test]
    fn agent_listing_delta_summary_renders_like_ts_attachment_message() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let one = MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::AgentListingDeltaSummary { count: 1 },
        );
        let many = MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::AgentListingDeltaSummary { count: 2 },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let one_output = renderer.render(&UiNode::column(vec![render_message_v2(&one)]));
        let many_output = renderer.render(&UiNode::column(vec![render_message_v2(&many)]));

        assert!(one_output.contains("1 agent type available"));
        assert!(many_output.contains("2 agent types available"));
        assert_eq!(message_to_text(&one), "1 agent type available");
        assert_eq!(message_to_text(&many), "2 agent types available");
    }

    #[test]
    fn virtual_message_list_create() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let state = VirtualMessageListState::new(10, 80).unwrap();
        assert_eq!(state.total_lines(), 0);
        assert_eq!(state.message_count(), 0);
    }

    #[test]
    fn virtual_message_list_rejects_zero_rows() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert!(VirtualMessageListState::new(0, 80).is_err());
    }

    #[test]
    fn virtual_message_list_push_and_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualMessageListState::new(5, 80).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text("hi there".to_string()),
        ));
        assert_eq!(state.message_count(), 2);
        assert!(state.total_lines() >= 2);
    }

    #[test]
    fn virtual_message_list_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualMessageListState::new(3, 80).unwrap();
        for i in 0..10 {
            state.push(MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text(format!("message {i}")),
            ));
        }
        // Should auto-scroll to bottom
        assert!(state.offset > 0);

        // Scroll up
        state.scroll_up();
        let offset1 = state.offset;
        state.scroll_up();
        assert!(state.offset < offset1);

        // Scroll down
        state.scroll_down();
        state.scroll_down();
    }

    #[test]
    fn virtual_message_list_page_scroll() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualMessageListState::new(5, 80).unwrap();
        for i in 0..20 {
            state.push(MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text(format!("message {i}")),
            ));
        }
        let initial_offset = state.offset;

        state.scroll_page_up();
        assert!(state.offset < initial_offset);

        state.scroll_page_down();
    }

    #[test]
    fn virtual_message_list_search() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualMessageListState::new(10, 80).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello world".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("foo bar".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello again".to_string()),
        ));

        let matches = state.search("hello");
        assert_eq!(matches.len(), 2);
        assert!(matches.contains(&0));
        assert!(matches.contains(&2));
    }

    #[test]
    fn virtual_message_list_clear() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = VirtualMessageListState::new(10, 80).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        ));
        assert_eq!(state.message_count(), 1);

        state.clear();
        assert_eq!(state.message_count(), 0);
        assert_eq!(state.total_lines(), 0);
    }

    #[test]
    fn message_group_manager_empty() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut manager = MessageGroupManager::new();
        manager.analyze(&[]);
        assert!(manager.groups.is_empty());
    }

    #[test]
    fn message_group_manager_tool_calls() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut manager = MessageGroupManager::new();
        let messages = vec![
            MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text("hello".to_string()),
            ),
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "read".to_string(),
                    input_summary: None,
                    status: ToolStatus::Done,
                },
            ),
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "write".to_string(),
                    input_summary: None,
                    status: ToolStatus::Done,
                },
            ),
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "edit".to_string(),
                    input_summary: None,
                    status: ToolStatus::Done,
                },
            ),
        ];
        manager.analyze(&messages);
        assert_eq!(manager.groups.len(), 1);
        assert_eq!(manager.groups[0].indices.len(), 3);
        assert_eq!(manager.groups[0].group_type, MessageGroupType::ToolCalls);
    }

    #[test]
    fn message_group_manager_toggle() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut manager = MessageGroupManager::new();
        let messages = vec![
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "read".to_string(),
                    input_summary: None,
                    status: ToolStatus::Done,
                },
            ),
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "write".to_string(),
                    input_summary: None,
                    status: ToolStatus::Done,
                },
            ),
        ];
        manager.analyze(&messages);
        assert!(!manager.groups[0].collapsed);

        manager.toggle_group(0);
        assert!(manager.groups[0].collapsed);

        manager.toggle_group(0);
        assert!(!manager.groups[0].collapsed);
    }

    #[test]
    fn message_group_manager_summary() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut manager = MessageGroupManager::new();
        let messages = vec![
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "read".to_string(),
                    input_summary: None,
                    status: ToolStatus::Done,
                },
            ),
            MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "write".to_string(),
                    input_summary: None,
                    status: ToolStatus::Done,
                },
            ),
        ];
        manager.analyze(&messages);
        let summary = manager.group_summary(0, &messages);
        assert!(summary.is_some());
        assert!(summary.unwrap().contains("2 tool calls"));
    }

    #[test]
    fn export_options_new() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let options = ExportOptions::plain_text();
        assert_eq!(options.format, ExportFormat::PlainText);
        assert!(options.include_metadata);
    }

    #[test]
    fn export_plain_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages = vec![
            MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text("hello".to_string()),
            ),
            MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Text("hi there".to_string()),
            ),
        ];
        let options = ExportOptions::plain_text();
        let output = MessageExporter::export(&messages, &options);
        assert!(output.contains("[user] hello"));
        assert!(output.contains("[assistant] hi there"));
    }

    #[test]
    fn export_markdown() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages = vec![
            MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text("hello".to_string()),
            ),
            MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Text("hi there".to_string()),
            ),
        ];
        let options = ExportOptions::markdown();
        let output = MessageExporter::export(&messages, &options);
        assert!(output.contains("# Conversation Export"));
        assert!(output.contains("## User"));
        assert!(output.contains("## Assistant"));
    }

    #[test]
    fn export_json() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages = vec![MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        )];
        let options = ExportOptions::json();
        let output = MessageExporter::export(&messages, &options);
        assert!(output.contains(r#""role": "user""#));
        assert!(output.contains(r#""content": "hello""#));
    }

    #[test]
    fn export_max_messages() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let messages = vec![
            MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text("msg1".to_string()),
            ),
            MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text("msg2".to_string()),
            ),
            MessageItemV2::new(
                MessageRoleV2::User,
                MessageBlockV2::Text("msg3".to_string()),
            ),
        ];
        let mut options = ExportOptions::plain_text();
        options.max_messages = 2;
        let output = MessageExporter::export(&messages, &options);
        assert!(output.contains("msg1"));
        assert!(output.contains("msg2"));
        assert!(!output.contains("msg3"));
    }

    // ── Timestamp Tests ──

    #[test]
    fn message_item_timestamp() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        )
        .with_timestamp(125);
        assert_eq!(msg.created_at_secs, 125);
    }

    #[test]
    fn format_timestamp_basic() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        assert_eq!(format_timestamp(0), "00:00");
        assert_eq!(format_timestamp(65), "01:05");
        assert_eq!(format_timestamp(3661), "01:01:01");
    }

    #[test]
    fn format_brief_timestamp_matches_legacy_ts_age_branches() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let now = Local.with_ymd_and_hms(2026, 6, 5, 20, 0, 0).unwrap();
        let same_day = Local
            .with_ymd_and_hms(2026, 6, 5, 13, 30, 0)
            .unwrap()
            .to_rfc3339();
        let recent = Local
            .with_ymd_and_hms(2026, 6, 2, 13, 30, 0)
            .unwrap()
            .to_rfc3339();
        let old = Local
            .with_ymd_and_hms(2026, 5, 20, 13, 30, 0)
            .unwrap()
            .to_rfc3339();

        assert_eq!(
            format_brief_timestamp(&same_day, now).unwrap(),
            format_time_like_ts(Local.with_ymd_and_hms(2026, 6, 5, 13, 30, 0).unwrap())
        );
        assert_eq!(
            format_brief_timestamp(&recent, now).unwrap(),
            format!(
                "Tuesday, {}",
                format_time_like_ts(Local.with_ymd_and_hms(2026, 6, 2, 13, 30, 0).unwrap())
            )
        );
        assert_eq!(
            format_brief_timestamp(&old, now).unwrap(),
            format!(
                "Wednesday, May 20, {}",
                format_time_like_ts(Local.with_ymd_and_hms(2026, 5, 20, 13, 30, 0).unwrap())
            )
        );
        assert!(format_brief_timestamp("not-a-date", now).is_none());
    }

    #[test]
    fn messages_state_auto_timestamp() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.set_time(60);
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        ));
        assert_eq!(state.messages[0].created_at_secs, 60);
    }

    #[test]
    fn message_timestamp_in_render() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        )
        .with_timestamp(90);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));
        // opencode 风格：用户消息左边框 ┃
        assert!(
            output.contains("› hello"),
            "expected user marker in: {output}"
        );
        assert!(output.contains("hello"));
    }

    #[test]
    fn message_iso_timestamp_uses_legacy_brief_label_and_overrides_relative_secs() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let now = Local::now();
        let iso = Local
            .with_ymd_and_hms(now.year(), now.month(), now.day(), 13, 30, 0)
            .unwrap()
            .to_rfc3339();
        let msg = MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        )
        .with_timestamp(90)
        .with_iso_timestamp(iso);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let output = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        // opencode 风格：用户消息左边框
        assert!(
            output.contains("› hello"),
            "expected user marker in: {output}"
        );
        assert!(output.contains("hello"));
    }

    #[test]
    fn virtual_message_list_renders_iso_timestamp_on_first_line_only() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let now = Local::now();
        let iso = Local
            .with_ymd_and_hms(now.year(), now.month(), now.day(), 13, 30, 0)
            .unwrap()
            .to_rfc3339();
        let expected_ts = format_brief_timestamp(&iso, now).unwrap();
        let mut state = VirtualMessageListState::new(5, 80).unwrap();
        state.push(
            MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Markdown("first\nsecond".to_string()),
            )
            .with_iso_timestamp(iso),
        );

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render());

        assert!(output.contains(&format!("{expected_ts} assistant: first")));
        assert!(output.contains("assistant: second"));
        assert_eq!(output.matches(&expected_ts).count(), 1);
    }

    #[test]
    fn messages_state_hides_timestamps_by_default() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.set_time(90);
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        ));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(!output.contains("01:30"));
        // opencode 风格：用户消息左边框 ┃
        assert!(
            output.contains("› hello"),
            "expected user marker in: {output}"
        );
        assert!(output.contains("hello"));
    }

    #[test]
    fn messages_state_timestamp_toggle_controls_rendering() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.set_time(90);
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        ));

        state.toggle_timestamps();

        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(state.show_timestamps);
        // opencode 风格：用户消息左边框 ┃
        assert!(
            output.contains("› hello"),
            "expected user marker in: {output}"
        );
        assert!(output.contains("hello"));
    }

    #[test]
    fn redacted_thinking_renders_legacy_static_label_without_length_or_prefix() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::AssistantRedactedThinking {
                original_length: 1234,
            },
        )
        .with_timestamp(90);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let direct = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));
        assert!(direct.contains(LEGACY_REDACTED_THINKING_LABEL));
        assert!(!direct.contains("1234"));
        assert!(!direct.contains("redacted"));
        assert!(!direct.contains("assistant:"));
        assert!(!direct.contains("01:30"));

        let mut state = MessagesStateV2::new(10).unwrap();
        state.set_show_timestamps(true);
        state.push(msg);
        let list_output = renderer.render(&state.render().unwrap());
        assert!(list_output.contains(LEGACY_REDACTED_THINKING_LABEL));
        assert!(!list_output.contains("1234"));
        assert!(!list_output.contains("redacted"));
        assert!(!list_output.contains("assistant:"));
        assert!(!list_output.contains("01:30"));
    }

    #[test]
    fn bash_output_renders_multicolor_tail_and_hidden_count() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let output = (1..=7)
            .map(|n| {
                if n == 6 {
                    "warning: check configuration".to_string()
                } else if n == 7 {
                    "error: command failed".to_string()
                } else {
                    format!("line {n}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::BashOutput {
                output,
                exit_code: Some(1),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 12).unwrap(),
            crate::RenderOptions::terminal(),
        );

        let rendered = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(rendered.contains("\x1b["));
        assert!(rendered.contains("warning: check configuration"));
        assert!(rendered.contains("error: command failed"));
        assert!(rendered.contains("+2 lines"));
        assert!(rendered.contains("exit 1"));
        assert!(!rendered.contains("line 1"));
    }

    #[test]
    fn diff_code_block_renders_added_removed_lines_with_terminal_color() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let msg = MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Code {
                language: "diff".to_string(),
                code: "@@ -1,2 +1,2 @@\n-old value\n+new value\n context".to_string(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 10).unwrap(),
            crate::RenderOptions::terminal(),
        );

        let rendered = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(rendered.contains("\x1b["));
        assert!(rendered.contains("@@ -1,2 +1,2 @@"));
        assert!(rendered.contains("-old value"));
        assert!(rendered.contains("+new value"));
    }

    #[test]
    fn long_tool_result_partially_hides_content_by_default() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let content = (1..=25)
            .map(|n| format!("result line {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let msg = MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "Generic".to_string(),
                content,
                is_error: false,
                plan_dirs: Vec::new(),
            },
        );
        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 30).unwrap(),
            crate::RenderOptions::snapshot(),
        );

        let rendered = renderer.render(&UiNode::column(vec![render_message_v2(&msg)]));

        assert!(rendered.contains("result line 1"));
        assert!(rendered.contains("... 6 lines hidden"));
        assert!(!rendered.contains("result line 10"));
    }

    #[test]
    fn hide_past_thinking_keeps_only_latest_current_turn_thinking_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(20).unwrap();
        state.set_hide_past_thinking(true);
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("first prompt".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Thinking,
            MessageBlockV2::Thinking("old turn thinking".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("second prompt".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Thinking,
            MessageBlockV2::Thinking("current turn first".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Tool,
            MessageBlockV2::ToolResult {
                name: "Read".to_string(),
                content: "ok".to_string(),
                is_error: false,
                plan_dirs: Vec::new(),
            },
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Thinking,
            MessageBlockV2::Thinking("current turn latest".to_string()),
        ));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 10).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(!output.contains("old turn thinking"));
        assert!(!output.contains("current turn first"));
        assert!(output.contains("current turn latest"));
        assert!(output.contains("second prompt"));
        assert!(output.contains("Read result: ok"));
    }

    #[test]
    fn hide_past_thinking_stops_at_previous_user_turn_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(20).unwrap();
        state.set_hide_past_thinking(true);
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("first prompt".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Thinking,
            MessageBlockV2::Thinking("previous turn thinking".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("new prompt without thinking".to_string()),
        ));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 8).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(!output.contains("previous turn thinking"));
        assert!(output.contains("new prompt without thinking"));
    }

    #[test]
    fn streaming_thinking_visible_hides_all_completed_thinking_like_legacy_ts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(20).unwrap();
        state.set_hide_past_thinking(true);
        state.set_streaming_thinking_visible(true);
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("prompt".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::Thinking,
            MessageBlockV2::Thinking("completed thinking".to_string()),
        ));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 6).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(!output.contains("completed thinking"));
        assert!(output.contains("prompt"));
    }

    #[test]
    fn thinking_renders_when_hide_past_thinking_is_disabled() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(20).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::Thinking,
            MessageBlockV2::Thinking("visible thinking".to_string()),
        ));

        let renderer = crate::Renderer::new(
            crate::Viewport::new(100, 4).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());

        assert!(output.contains("visible thinking"));
    }

    // ── Message Operation Tests ──

    #[test]
    fn message_copy_operation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("copy me".to_string()),
        ));
        let content = state.copy_message(0);
        assert_eq!(content, Some("copy me".to_string()));
        assert_eq!(
            state.last_operation.as_ref().unwrap().operation,
            MessageOperation::Copy
        );
    }

    #[test]
    fn message_delete_operation() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("delete me".to_string()),
        ));
        assert_eq!(state.messages.len(), 1);
        let ok = state.delete_message(0);
        assert!(ok);
        assert_eq!(state.messages.len(), 0);
        assert_eq!(
            state.last_operation.as_ref().unwrap().operation,
            MessageOperation::Delete
        );
    }

    #[test]
    fn message_select_deselect() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello".to_string()),
        ));
        state.select_message(0);
        assert_eq!(state.selected_message, Some(0));
        state.deselect_message();
        assert_eq!(state.selected_message, None);
    }

    #[test]
    fn message_text_extraction() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(10).unwrap();
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::Text("hello world".to_string()),
        ));
        state.push(MessageItemV2::new(
            MessageRoleV2::User,
            MessageBlockV2::AgentListingDeltaSummary { count: 2 },
        ));
        assert_eq!(state.message_text(0), Some("hello world".to_string()));
        assert_eq!(
            state.message_text(1),
            Some("2 agent types available".to_string())
        );
        assert_eq!(state.message_text(99), None);
    }

    #[test]
    fn syntax_highlighting_policy_is_session_scoped() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        fn text_styles(node: &UiNode, output: &mut Vec<(String, TextStyle)>) {
            match node {
                UiNode::Text(text) => output.push((text.text.clone(), text.style.clone())),
                UiNode::Box { children, .. } => {
                    for child in children {
                        text_styles(child, output);
                    }
                }
                UiNode::EmptyLine => {}
            }
        }

        let message = MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Code {
                language: "rust".to_string(),
                code: "fn main() {}".to_string(),
            },
        );
        let mut enabled = MessagesStateV2::new(20).unwrap();
        enabled.set_viewport_width(80);
        enabled.push(message.clone());
        let mut enabled_styles = Vec::new();
        text_styles(&enabled.render().unwrap(), &mut enabled_styles);
        assert!(
            enabled_styles
                .iter()
                .any(|(text, style)| { text.contains("fn") && style.color.is_some() })
        );

        let mut disabled = MessagesStateV2::new(20).unwrap();
        disabled.set_viewport_width(80);
        disabled.set_syntax_highlighting(false);
        disabled.push(message);
        let mut disabled_styles = Vec::new();
        text_styles(&disabled.render().unwrap(), &mut disabled_styles);
        assert!(
            disabled_styles
                .iter()
                .any(|(text, style)| { text.contains("fn main") && style.color.is_none() })
        );
    }
    #[test]
    fn scroll_cache_reuses_lines_and_detects_direct_message_edits() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(5).unwrap();
        state.set_viewport_width(40);
        state.push(MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text("old text".into()),
        ));
        let first = state.cached_message_lines(0, &state.messages[0]);
        state.scroll_up_by(3);
        let reused = state.cached_message_lines(0, &state.messages[0]);
        assert!(std::sync::Arc::ptr_eq(&first, &reused));
        state.messages[0].block = MessageBlockV2::Text("new text".into());
        let edited = state.cached_message_lines(0, &state.messages[0]);
        assert!(!std::sync::Arc::ptr_eq(&first, &edited));
        state.set_viewport_width(10);
        let resized = state.cached_message_lines(0, &state.messages[0]);
        assert!(!std::sync::Arc::ptr_eq(&edited, &resized));
        state.set_show_timestamps(true);
        let timestamped = state.cached_message_lines(0, &state.messages[0]);
        assert!(!std::sync::Arc::ptr_eq(&resized, &timestamped));
        state.set_syntax_highlighting(false);
        let unhighlighted = state.cached_message_lines(0, &state.messages[0]);
        assert!(!std::sync::Arc::ptr_eq(&timestamped, &unhighlighted));
        state.messages[0].collapsed = true;
        let collapsed = state.cached_message_lines(0, &state.messages[0]);
        assert!(!std::sync::Arc::ptr_eq(&unhighlighted, &collapsed));
    }

    #[test]
    fn manual_scroll_reaches_last_content_row_with_indicator() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(5).unwrap();
        state.auto_scroll = false;
        for i in 0..40 {
            state.push(MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Text(format!("line-{i}")),
            ));
        }
        state.scroll_down_by(usize::MAX);
        let renderer = crate::Renderer::new(
            crate::Viewport::new(80, 5).unwrap(),
            crate::RenderOptions::snapshot(),
        );
        let output = renderer.render(&state.render().unwrap());
        assert!(output.contains("line-39"), "{output}");
        assert!(state.is_at_bottom());
    }
    #[test]
    fn click_hit_testing_matches_visible_rows_without_flattening_text() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(8).unwrap();
        state.set_viewport_width(40);
        for index in 0..300 {
            state.push(MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Text(format!("message {index}")),
            ));
        }
        let lines = state.rendered_transcript_lines();
        state.auto_scroll = true;
        for row in 0..8 {
            assert_eq!(
                state.message_index_at_visible_row(row),
                Some(lines[lines.len() - 8 + row].message_index)
            );
        }
        state.auto_scroll = false;
        state.offset = 20;
        for row in 0..7 {
            assert_eq!(
                state.message_index_at_visible_row(row),
                Some(lines[20 + row].message_index)
            );
        }
        assert_eq!(state.message_index_at_visible_row(7), None);
        assert!(!state.is_collapsible_summary_row(7));
        assert_eq!(state.toggle_collapse_at_visible_row(7), None);
        assert_eq!(state.message_index_at_visible_row(8), None);
    }

    #[test]
    fn expanding_one_message_reuses_other_message_layouts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(8).unwrap();
        state.set_viewport_width(60);
        state.auto_scroll = false;
        state.push(
            MessageItemV2::new(
                MessageRoleV2::Assistant,
                MessageBlockV2::Thinking("detail one\ndetail two".into()),
            )
            .collapsible(),
        );
        state.push(MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text("unrelated".into()),
        ));
        let untouched = state.cached_message_lines(1, &state.messages[1]);
        assert_eq!(state.toggle_collapse_at_visible_row(0), Some(0));
        assert!(std::sync::Arc::ptr_eq(
            &untouched,
            &state.cached_message_lines(1, &state.messages[1])
        ));
        assert!(!state.auto_scroll);
    }
}

#[cfg(test)]
mod file_change_detail_tests {
    use super::*;
    #[test]
    fn cli_file_change_patch_keeps_line_numbers_and_counts() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let payload = serde_json::json!({"filePath":r"\\?\C:\work\a.py","structuredPatch":[{"oldStart":8,"newStart":8,"lines":[" context","-old","+new"]}]});
        let (header, lines) = file_change_rows("Edit", &payload.to_string()).unwrap();
        assert!(header.contains("+1 -1"));
        assert!(!header.contains(r"\\?\"));
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("-") && line.contains("9"))
        );
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with("+") && line.contains("new"))
        );
    }
    #[test]
    fn cli_tool_details_bound_giant_lines_before_highlighting() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let source = "x".repeat(2_000_000);
        let shown = bounded_tool_detail(&source, 12);
        assert!(shown.len() < 2100);
        let source = "line\n".repeat(10000);
        assert!(bounded_tool_detail(&source, 12).lines().count() <= 14);
    }
    #[test]
    fn cli_file_creation_and_failed_edit_are_distinct() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let created = serde_json::json!({"type":"create","filePath":"calc.py","content":"a\nb\n"});
        assert!(
            file_change_rows("Write", &created.to_string())
                .unwrap()
                .0
                .contains("创建 calc.py  +2 -0")
        );
        assert!(file_change_rows("Edit", r#"{"filePath":"a.py","success":false}"#).is_none());
    }
}

#[cfg(test)]
mod independent_tool_toggle_tests {
    use super::*;
    #[test]
    fn multiple_tools_remain_independently_clickable_at_narrow_width() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(100).unwrap();
        state.set_viewport_width(28);
        state.auto_scroll = false;
        for index in 0..2 {
            let mut item = MessageItemV2::new(
                MessageRoleV2::Tool,
                MessageBlockV2::ToolUse {
                    name: "Edit".into(),
                    input_summary: Some(
                        "a long description that must not wrap outside the hit map".into(),
                    ),
                    status: ToolStatus::Done,
                },
            )
            .tool_call(format!("tool-{index}"), "{\"file_path\":\"a.py\"}");
            item.finish_tool_call(serde_json::json!({"filePath":"a.py","structuredPatch":[{"oldStart":1,"newStart":1,"lines":[format!("+{}","x".repeat(100))]}]}).to_string(),false);
            state.push(item);
        }
        assert_eq!(state.toggle_collapse_at_visible_row(0), Some(0));
        let second_row = state.cached_message_lines(0, &state.messages[0]).len();
        assert_eq!(state.toggle_collapse_at_visible_row(second_row), Some(1));
        assert!(!state.messages[0].collapsed && !state.messages[1].collapsed);
        assert_eq!(state.toggle_collapse_at_visible_row(0), Some(0));
        assert!(state.messages[0].collapsed && !state.messages[1].collapsed);
        assert_eq!(state.toggle_collapse_at_visible_row(1), Some(1));
        assert!(state.messages.iter().all(|item| item.collapsed));
        assert_eq!(state.toggle_collapse_at_visible_row(1), Some(1));
        assert!(!state.messages[1].collapsed);
    }
}

#[cfg(test)]
mod streaming_click_snapshot_tests {
    use super::*;
    #[test]
    fn click_uses_last_visible_frame_when_output_arrives_before_redraw() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let mut state = MessagesStateV2::new(4).unwrap();
        state.set_viewport_width(60);
        state.push(MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text("before".into()),
        ));
        for id in ["first", "second"] {
            state.push(
                MessageItemV2::new(
                    MessageRoleV2::Tool,
                    MessageBlockV2::ToolUse {
                        name: "Bash".into(),
                        input_summary: None,
                        status: ToolStatus::Running,
                    },
                )
                .tool_call(id, "{\"command\":\"echo test\"}"),
            );
        }
        state.render().unwrap();
        // New output is queued but the terminal still shows the previous frame.
        state.push(MessageItemV2::new(
            MessageRoleV2::Assistant,
            MessageBlockV2::Text("new1\nnew2\nnew3\nnew4\nnew5".into()),
        ));
        assert_eq!(state.toggle_collapse_at_visible_row(1), Some(1));
        assert!(!state.messages[1].collapsed);
        assert!(state.messages[2].collapsed);
        assert_eq!(state.toggle_collapse_at_visible_row(1), Some(1));
        assert!(state.messages[1].collapsed);
    }
}
#[cfg(test)]
mod parsed_tool_render_tests {
    use super::*;
    fn rendered(name: &str, result: &str) -> String {
        crate::renderer::render_node_to_plain_text(&UiNode::column(
            render_tool_detail_result_lines(name, result, false, 80, true),
        ))
    }
    #[test]
    fn terminal_command_details_are_parsed_not_escaped_json() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::Zh);
        let output = rendered(
            "PowerShell",
            r#"{"stdout":"line one\nline two","stderr":"warning","exitCode":0}"#,
        );
        assert!(
            output.contains("标准输出")
                && output.contains("line one")
                && output.contains("line two")
                && output.contains("错误输出")
                && output.contains("退出码")
        );
        assert!(!output.contains("\\n") && !output.contains("\"stdout\""));
    }
    #[test]
    fn terminal_multiedit_shows_each_change() {
        let _locale_scope = poem_i18n::scoped_language(poem_i18n::Locale::En);
        let output = rendered(
            "MultiEdit",
            r#"{"filePath":"a.py","edits":[{"old_string":"old one","new_string":"new one"},{"old_string":"old two","new_string":"new two"}]}"#,
        );
        assert!(
            output.contains("第 1 次修改")
                && output.contains("第 2 次修改")
                && output.contains("new one")
                && output.contains("new two")
        );
    }
}
