//! PoemAI 核心后端抽象模块。
//!
//! 定义核心后端的错误类型、查询请求和后端trait接口。
//!
//! 文件名称：backend.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::cancellation::QueryControl;
use crate::model_router::TaskClass;
use poem_protocol::{
    ContentBlock, CoreHelloRequest, CoreHelloResponse, Message, PermissionBehavior, QueryEvent,
    SessionId,
};
use poem_telemetry::trace_context::TraceContext;
use std::error::Error;
use std::fmt::{Display, Formatter};

/// Rust core 错误。
///
/// 该错误只覆盖 core 后端抽象的第一阶段错误，不伪造 provider、tool 或 session 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    /// 请求不合法。
    InvalidRequest {
        /// 面向诊断的错误原因。
        reason: String,
    },
    /// 后端不可用。
    BackendUnavailable {
        /// 面向诊断的错误原因。
        reason: String,
    },
    /// 工具输入或执行失败；该错误会作为可恢复 ToolResult 返回模型。
    ToolExecution {
        /// 工具层保留的稳定错误原因。
        reason: String,
    },
    /// 查询已被取消。
    Cancelled,
    /// 查询在开始前已经超时。
    TimedOut {
        /// 面向诊断的错误原因。
        reason: String,
    },
    /// 权限系统拒绝执行。
    PermissionDenied {
        /// 面向诊断的错误原因。
        reason: String,
    },
    /// 内存持久化边界写入失败。
    Storage {
        /// 面向诊断的错误原因。
        reason: String,
    },
}

impl Display for CoreError {
    /// 将 core 错误转换为稳定文案（英文，供开发者和日志使用）。
    ///
    /// `self` 是待展示的错误；返回值用于测试和 CLI 诊断。
    /// 该函数不访问外部资源，也不会隐藏错误来源。
    /// 用户面向的消息请使用 `localized_message()` 方法。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            CoreError::InvalidRequest { reason } => {
                write!(formatter, "[{code}] Invalid request: {reason}")
            }
            CoreError::BackendUnavailable { reason } => {
                write!(formatter, "[{code}] Backend unavailable: {reason}")
            }
            CoreError::ToolExecution { reason } => write!(formatter, "[{code}] {reason}"),
            CoreError::Cancelled => write!(formatter, "[{code}] Query cancelled"),
            CoreError::TimedOut { reason } => {
                write!(formatter, "[{code}] Query timed out: {reason}")
            }
            CoreError::PermissionDenied { reason } => {
                write!(formatter, "[{code}] Permission denied: {reason}")
            }
            CoreError::Storage { reason } => write!(formatter, "[{code}] Storage failed: {reason}"),
        }
    }
}

impl CoreError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-core backend 子范围 0xP0011001–0xP0011007，与
    /// `message_key()`（i18n 翻译 key）配套：前者供机器/日志检索，后者供 UI 展示。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidRequest { .. } => "0xP0011001",
            Self::BackendUnavailable { .. } => "0xP0011002",
            Self::ToolExecution { .. } => "0xP0011003",
            Self::Cancelled => "0xP0011004",
            Self::TimedOut { .. } => "0xP0011005",
            Self::PermissionDenied { .. } => "0xP0011006",
            Self::Storage { .. } => "0xP0011007",
        }
    }

    /// 返回用于 UI 翻译的稳定 message key。
    pub fn message_key(&self) -> &'static str {
        match self {
            Self::InvalidRequest { .. } => "errors.core.invalidRequest",
            Self::BackendUnavailable { .. } => "errors.core.backendUnavailable",
            Self::ToolExecution { .. } => "errors.core.toolExecution",
            Self::Cancelled => "errors.core.cancelled",
            Self::TimedOut { .. } => "errors.core.timedOut",
            Self::PermissionDenied { .. } => "errors.core.permissionDenied",
            Self::Storage { .. } => "errors.core.storage",
        }
    }

    /// 按 locale 渲染用户可见错误。
    pub fn localized_message(&self, locale: poem_i18n::Locale) -> String {
        let catalog = poem_i18n::I18nCatalog::builtin();
        let reason = match self {
            Self::InvalidRequest { reason }
            | Self::BackendUnavailable { reason }
            | Self::ToolExecution { reason }
            | Self::TimedOut { reason }
            | Self::PermissionDenied { reason }
            | Self::Storage { reason } => Some(reason.as_str()),
            Self::Cancelled => None,
        };
        let params = reason.map(|value| [("reason", value)]).unwrap_or_default();
        catalog.t_with_params(locale, self.message_key(), &params)
    }
}

impl Error for CoreError {}

///
/// 该结构是旧 UI 或测试工具启动一轮 Rust core 查询时传入的最小输入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryStartRequest {
    /// 当前会话 ID。
    pub session_id: SessionId,
    /// 用户输入文本；第一阶段 mock core 仅做确定性回显，不调用模型。
    pub prompt: String,
    /// 用户输入内容块；为空时真实 core 会按 `prompt` 构造纯文本消息。
    pub user_content: Vec<ContentBlock>,
    /// 旧 isMeta 用户消息；模型可见，但不作为普通用户可见消息。
    pub meta_user_messages: Vec<Message>,
    /// 主用户消息是否为系统注入的 isMeta 输入。
    ///
    /// Channel 等外部事件仍是触发新 turn 的主输入，但不能被当成人工键入消息。
    pub primary_user_message_is_meta: bool,
    /// 查询控制选项，用于表达取消和超时。
    pub control: QueryControl,
    /// 当前 turn 的 W3C TraceContext。
    pub trace_context: Option<TraceContext>,
    /// 恢复出的历史消息。
    pub history: Vec<Message>,
    /// 非只读工具的权限行为。
    pub permission_behavior: PermissionBehavior,
    /// 最大工具循环轮数覆盖。
    ///
    /// 当值为 `None` 时使用 `constants::MAX_TOOL_LOOP_TURNS` 默认值。
    pub max_turns: Option<u32>,
    /// 当前 turn 的 token 预算。
    ///
    /// 当值为 `Some` 时，真实 core 会在模型正常 end_turn 后按旧 TS
    /// `checkTokenBudget()` 语义决定是否追加 meta 用户续写提示并继续请求模型。
    pub token_budget: Option<u64>,
    pub goal_state_path: Option<std::path::PathBuf>,
    pub goal_state_generation: Option<String>,
    /// 查询级最大输出 token 覆盖。
    ///
    /// 旧 TS 的 `maxOutputTokensOverride` 会在部分恢复路径中临时覆盖本轮模型请求的
    /// `max_tokens`。`None` 表示使用 provider/API 层默认值。
    pub max_output_tokens_override: Option<usize>,
    /// 是否启用 TS `tengu_otk_slot_v1` 对应的 max_output_tokens 升级重试。
    ///
    /// 该开关默认关闭，保持 TS feature flag 默认值；上层接入 GrowthBook/配置后可显式启用。
    pub max_output_tokens_escalation_enabled: bool,
    /// 模型 fallback 目标。
    ///
    /// 旧 TS query 主循环只有在 API retry 层触发 fallback 且存在 fallback 模型时，
    /// 才会切换模型并重试当前 turn。`None` 表示禁用该恢复路径。
    pub fallback_model: Option<String>,
    /// Optional per-turn model override. This wins over automatic routing.
    pub model_override: Option<String>,
    /// Requested task class; `Auto` uses deterministic input classification.
    pub task_class: TaskClass,
    /// Request the first-party fast inference tier for this turn.
    pub fast_mode: bool,
    /// Native user-command expansion effects. Never decoded from model tool input.
    pub initial_command_modifiers: poem_tools::ToolContextModifiers,
}

impl QueryStartRequest {
    /// 构造查询启动请求。
    ///
    /// `session_id` 是当前会话 ID；`prompt` 是用户输入文本。
    /// 返回值只保存输入，不触发模型请求、不执行工具、不写 session。
    /// 当前函数不失败；空输入由后端按自身语义处理。
    pub fn new(session_id: SessionId, prompt: impl Into<String>) -> Self {
        Self {
            session_id,
            prompt: prompt.into(),
            user_content: Vec::new(),
            meta_user_messages: Vec::new(),
            primary_user_message_is_meta: false,
            control: QueryControl::default(),
            trace_context: None,
            history: Vec::new(),
            permission_behavior: PermissionBehavior::Ask,
            max_turns: None,
            token_budget: None,
            goal_state_path: None,
            goal_state_generation: None,
            max_output_tokens_override: None,
            max_output_tokens_escalation_enabled: false,
            fallback_model: None,
            model_override: None,
            task_class: TaskClass::Auto,
            fast_mode: false,
            initial_command_modifiers: poem_tools::ToolContextModifiers::default(),
        }
    }

    /// 设置查询控制选项。
    ///
    /// `self` 是待更新的查询请求；`control` 是取消和超时配置。
    /// 返回值是带新控制选项的请求对象，不修改原对象以外的任何状态。
    /// 该函数不访问外部资源，也不会失败。
    pub fn with_control(mut self, control: QueryControl) -> Self {
        self.control = control;
        self
    }

    /// 设置当前 turn 的 W3C TraceContext。
    pub fn with_trace_context(mut self, trace_context: TraceContext) -> Self {
        self.trace_context = Some(trace_context);
        self
    }

    /// 设置历史消息。
    ///
    /// `self` 是待更新请求；`history` 是从 transcript 或调用方上下文恢复出的消息。
    /// 返回值会在真实 core 构造模型请求时把历史消息放在新用户输入之前。
    /// 该函数只修改内存对象，不读取 transcript，也不调用模型。
    pub fn with_history(mut self, history: Vec<Message>) -> Self {
        self.history = history;
        self
    }

    /// 设置用户输入内容块。
    ///
    /// `prompt` 仍保留为文本表示，用于 slash/日志/回显等路径；真实模型请求优先使用
    /// 这里传入的块，以支持图片等多模态输入。
    pub fn with_user_content(mut self, user_content: Vec<ContentBlock>) -> Self {
        self.user_content = user_content;
        self
    }

    /// 设置旧 isMeta 用户消息。
    pub fn with_meta_user_messages(mut self, meta_user_messages: Vec<Message>) -> Self {
        self.meta_user_messages = meta_user_messages;
        self
    }

    /// 标记本轮主输入为模型可见、普通 transcript UI 隐藏的 isMeta 消息。
    pub fn with_primary_user_message_meta(mut self, is_meta: bool) -> Self {
        self.primary_user_message_is_meta = is_meta;
        self
    }

    /// 设置权限行为。
    ///
    /// `self` 是待更新请求；`permission_behavior` 是非只读工具遇到权限检查时采用的行为。
    /// 返回值只更新内存请求，不执行工具，也不触发 UI。
    pub fn with_permission_behavior(mut self, permission_behavior: PermissionBehavior) -> Self {
        self.permission_behavior = permission_behavior;
        self
    }

    /// 设置最大工具循环轮数。
    ///
    /// `self` 是待更新请求；`max_turns` 是最大轮数。
    /// 返回值只更新内存请求，不执行工具。
    pub fn with_max_turns(mut self, max_turns: u32) -> Self {
        self.max_turns = Some(max_turns);
        self
    }

    /// 设置当前 turn 的 token 预算。
    ///
    /// `self` 是待更新请求；`token_budget` 是输出 token 目标。值为 0 时仍会保留在
    /// 请求中，由真实 core 的 token budget 检查按无效预算停止语义处理。
    pub fn with_token_budget(mut self, token_budget: u64) -> Self {
        self.token_budget = Some(token_budget);
        self
    }

    /// 设置查询级最大输出 token 覆盖。
    ///
    /// `self` 是待更新请求；`max_output_tokens` 是传给模型 provider 的 `max_tokens`。
    /// 该函数只设置本轮查询输入，不读取环境变量，也不执行 provider。
    pub fn with_max_output_tokens_override(mut self, max_output_tokens: usize) -> Self {
        self.max_output_tokens_override = Some(max_output_tokens);
        self
    }

    /// 启用旧 TS `tengu_otk_slot_v1` 对应的 max_output_tokens 升级重试。
    ///
    /// 启用后，真实 core 在第一次遇到 `max_tokens` 且未设置
    /// `POEM_CODE_MAX_OUTPUT_TOKENS` 时，会先把同一模型请求升级到 64000 token 重试。
    pub fn with_max_output_tokens_escalation(mut self) -> Self {
        self.max_output_tokens_escalation_enabled = true;
        self
    }

    /// 设置模型 fallback 目标。
    ///
    /// `fallback_model` 是 provider 触发 fallback 时允许切换到的模型名称。空白值会被
    /// 保留到真实 core 校验路径中，由恢复分支拒绝，避免静默切到无效模型。
    pub fn with_fallback_model(mut self, fallback_model: impl Into<String>) -> Self {
        self.fallback_model = Some(fallback_model.into());
        self
    }

    pub fn with_model_override(mut self, model: impl Into<String>) -> Self {
        self.model_override = Some(model.into());
        self
    }

    pub fn with_task_class(mut self, task_class: TaskClass) -> Self {
        self.task_class = task_class;
        self
    }

    pub fn with_fast_mode(mut self, enabled: bool) -> Self {
        self.fast_mode = enabled;
        self
    }
}

/// Rust core 后端抽象。
///
/// 该 trait 为旧核心、Rust mock core 和后续真实 Rust core 提供统一边界。
pub trait CoreBackend {
    /// 执行 core.hello 握手。
    ///
    /// `request` 是调用方协议版本和名称；返回值声明当前 core 版本、后端类型和能力。
    /// 该函数不应读取用户数据，也不应连接真实模型。
    /// 当后端不可用或协议不兼容时返回 `CoreError`。
    fn hello(&self, request: CoreHelloRequest) -> Result<CoreHelloResponse, CoreError>;

    /// 启动一轮查询。
    ///
    /// `request` 是最小查询输入；返回值是按顺序产出的查询事件集合。
    /// 第一阶段实现允许 mock 后端返回确定性事件，真实后端后续会改为流式接口。
    /// 该函数不得执行未授权工具；遇到取消时返回 `CoreError::Cancelled`。
    fn start_query(&self, request: QueryStartRequest) -> Result<Vec<QueryEvent>, CoreError>;
}
