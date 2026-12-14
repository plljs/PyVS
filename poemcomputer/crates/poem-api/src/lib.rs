//! PoemAI 模型 API 抽象模块。
//!
//! 本 crate 提供模型 provider 抽象、测试 provider 和 HTTP provider 边界。
//! HTTP provider 使用 reqwest 发起 HTTP 请求，支持 SSE 流式响应和自动重试；
//! 测试 provider 仅用于单元测试和 fixture。
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

use poem_i18n::t_with_params;

/// 默认模型 ID。
///
/// 当未指定模型时使用此值。与 model_registry 中的默认模型保持一致。
pub const DEFAULT_MODEL_ID: &str = "claude-sonnet-4-20250514";

/// 默认最大输出 token 数。
///
/// 当请求未指定 max_tokens 时使用此值。
pub const DEFAULT_MAX_TOKENS: usize = 16384;

/// Maximum value accepted by the OpenAI-compatible gateways used by PoemAI.
///
/// Keep this at the API boundary as well as in UI validation: settings files
/// and agent profiles are user-editable and may bypass the UI entirely.
pub const MAX_PROVIDER_MAX_TOKENS: usize = 393_216;

pub mod cloud_auth;
pub mod custom_reasoning;
pub mod enhanced_tokenizer;
pub mod errors;
pub mod fallback;
pub mod fast_mode;
pub mod formats;
pub mod logging;
pub mod memos_embedder;
pub mod memos_mmr;
pub mod memos_neo4j;
pub mod memos_qdrant;
pub mod memos_reranker;
pub mod memos_reranker_strategy;
pub mod memos_text_similarity;
pub mod memos_vllm;
pub mod provider;
pub mod provider_router;
pub mod providers;
pub mod query_engine;
pub mod reliability;
pub mod response_cache;
pub mod retry;
pub mod runtime_decorators;
pub mod streaming;
pub mod thinking;
pub mod token_estimator;

pub use enhanced_tokenizer::{EnhancedTokenEstimator, ImageDetail, TokenEstimate};

// 导出 provider 检测和模型配置公共 API
pub use provider::{
    MODEL_CONFIGS, ModelConfig, detect_provider_from_env, detect_provider_from_url,
    resolve_model_id_for_provider,
};
pub use provider_router::MultiplexModelProvider;
pub use response_cache::{
    CachedModelProvider, ExactResponseCache, ResponseCacheConfig, ResponseCacheStats,
    global_exact_response_cache, is_cache_eligible,
};
pub use runtime_decorators::{
    DecoratedProvider, EventEmittingProvider, RateLimitedProvider, SemanticCacheProvider,
};

// 导出 fallback 公共 API
pub use fallback::{
    DEFAULT_MAX_529_RETRIES, FallbackConfig, FallbackTracker, handle_fallback_triggered,
    is_429_error, is_529_error, is_transient_capacity_error,
};

use bytes::Bytes;
use futures::Stream;
use poem_protocol::{
    ContentBlock, Message, MessageRole, QueryEvent, SessionId, ToolUse, ToolUseId,
};
use std::env;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio_stream::StreamExt;

// =============================================================================
// Prompt Caching 类型（提示缓存）
// =============================================================================

/// Prompt caching 控制。
///
/// 对齐 TS `BetaToolWithExtras.cache_control`，用于标记 system prompt 块和工具定义
/// 的缓存策略。Anthropic 服务端 prompt caching 要求在稳定前缀末尾添加此标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheControl {
    /// 缓存类型。当前仅支持 `"ephemeral"`。
    pub cache_type: CacheType,
    /// 缓存作用域。对齐 TS `cache_control.scope`。
    pub scope: Option<CacheScope>,
    /// 缓存 TTL。对齐 TS `cache_control.ttl`。
    pub ttl: Option<CacheTtl>,
}

/// 缓存类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheType {
    /// 短期缓存（5分钟或由服务端决定）。
    Ephemeral,
}

/// 缓存作用域。
///
/// 对齐 TS `CacheScope`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheScope {
    /// 全局缓存。
    Global,
    /// 组织级缓存。
    Org,
}

/// 缓存 TTL。
///
/// 对齐 TS `cache_control.ttl`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CacheTtl {
    /// 5 分钟。
    FiveMinutes,
    /// 1 小时。
    OneHour,
}

impl CacheControl {
    /// 创建 ephemeral 缓存控制（最常用的默认形式）。
    pub fn ephemeral() -> Self {
        Self {
            cache_type: CacheType::Ephemeral,
            scope: None,
            ttl: None,
        }
    }

    /// 创建带作用域的 ephemeral 缓存控制。
    pub fn ephemeral_with_scope(scope: CacheScope) -> Self {
        Self {
            cache_type: CacheType::Ephemeral,
            scope: Some(scope),
            ttl: None,
        }
    }

    /// 创建带 TTL 的 ephemeral 缓存控制。
    pub fn ephemeral_with_ttl(ttl: CacheTtl) -> Self {
        Self {
            cache_type: CacheType::Ephemeral,
            scope: None,
            ttl: Some(ttl),
        }
    }

    /// 渲染为 JSON 值。
    pub fn to_json(&self) -> serde_json::Value {
        let mut obj = serde_json::json!({
            "type": "ephemeral"
        });
        if let Some(scope) = &self.scope {
            obj["scope"] = match scope {
                CacheScope::Global => "global",
                CacheScope::Org => "org",
            }
            .into();
        }
        if let Some(ttl) = &self.ttl {
            obj["ttl"] = match ttl {
                CacheTtl::FiveMinutes => "5m",
                CacheTtl::OneHour => "1h",
            }
            .into();
        }
        obj
    }
}

/// System prompt 块。
///
/// 对齐 TS `SystemPromptBlock`，包含文本和缓存控制。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPromptBlock {
    /// 文本内容。
    pub text: String,
    /// 缓存控制。
    pub cache_control: Option<CacheControl>,
}

impl SystemPromptBlock {
    /// 创建普通文本块。
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            cache_control: None,
        }
    }

    /// 创建带缓存控制的文本块。
    pub fn text_with_cache(text: impl Into<String>, cache_control: CacheControl) -> Self {
        Self {
            text: text.into(),
            cache_control: Some(cache_control),
        }
    }
}

/// API 错误。
///
/// 该错误覆盖 provider 名称、请求字段、取消和超时边界，不包含真实 HTTP 错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// 请求不合法。
    InvalidRequest {
        /// 错误原因。
        reason: String,
    },
    /// provider 不可用。
    ProviderUnavailable {
        /// 错误原因。
        reason: String,
    },
    /// HTTP 请求失败。
    Http {
        /// 错误原因。
        reason: String,
    },
    /// HTTP 响应解析失败。
    Parse {
        /// 错误原因。
        reason: String,
    },
    /// 请求被取消。
    Cancelled,
    /// 请求超时。
    TimedOut {
        /// 错误原因。
        reason: String,
    },
    /// 速率限制错误（HTTP 429）。
    ///
    /// 包含可选的 retry-after 秒数，用于指数退避计算。
    RateLimit {
        /// 错误原因。
        reason: String,
        /// 建议重试等待秒数。
        retry_after_seconds: Option<u64>,
    },
    /// Prompt 过长错误（HTTP 400 + prompt_too_long）。
    ///
    /// 当检测到该错误时，应触发 compact 后重试。
    PromptTooLong {
        /// 错误原因。
        reason: String,
    },
    /// 最大输出 token 错误（HTTP 400 + max_tokens）。
    MaxOutputTokens {
        /// 错误原因。
        reason: String,
    },
    /// 模型 fallback 已触发。
    ///
    /// 旧 TS API retry 层遇到高负载等条件时会把该错误抛给 query 主循环，
    /// 由主循环切换到 fallback 模型并清理本次失败尝试状态后重试。
    FallbackTriggered {
        /// 原始模型名称。
        original_model: String,
        /// fallback 模型名称。
        fallback_model: String,
    },
}

impl Display for ApiError {
    /// 将 API 错误转换为稳定文案（英文，供开发者和日志使用）。
    ///
    /// `self` 是待展示错误；返回值用于测试和诊断。
    /// 该函数不访问网络，也不会泄漏密钥。
    /// 用户面向的消息请使用 `localized_message()` 方法。
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            ApiError::InvalidRequest { reason } => {
                write!(formatter, "[{code}] Invalid API request: {reason}")
            }
            ApiError::ProviderUnavailable { reason } => {
                write!(formatter, "[{code}] Model provider unavailable: {reason}")
            }
            ApiError::Http { reason } => {
                write!(formatter, "[{code}] API HTTP request failed: {reason}")
            }
            ApiError::Parse { reason } => {
                write!(formatter, "[{code}] API response parse failed: {reason}")
            }
            ApiError::Cancelled => write!(formatter, "[{code}] API request cancelled"),
            ApiError::TimedOut { reason } => {
                write!(formatter, "[{code}] API request timed out: {reason}")
            }
            ApiError::RateLimit { reason, .. } => {
                write!(formatter, "[{code}] API rate limit: {reason}")
            }
            ApiError::PromptTooLong { reason } => {
                write!(formatter, "[{code}] API prompt too long: {reason}")
            }
            ApiError::MaxOutputTokens { reason } => {
                write!(formatter, "[{code}] API max output tokens: {reason}")
            }
            ApiError::FallbackTriggered {
                original_model,
                fallback_model,
            } => write!(
                formatter,
                "[{code}] API model fallback: {original_model} -> {fallback_model}"
            ),
        }
    }
}

impl Error for ApiError {}

impl ApiError {
    /// 返回机器可识别且向后兼容的稳定错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            Self::InvalidRequest { .. } => "api.invalid_request",
            Self::ProviderUnavailable { .. } => "api.provider_unavailable",
            Self::Http { .. } => "api.http",
            Self::Parse { .. } => "api.parse",
            Self::Cancelled => "api.cancelled",
            Self::TimedOut { .. } => "api.timed_out",
            Self::RateLimit { .. } => "api.rate_limit",
            Self::PromptTooLong { .. } => "api.prompt_too_long",
            Self::MaxOutputTokens { .. } => "api.max_output_tokens",
            Self::FallbackTriggered { .. } => "api.fallback_triggered",
        }
    }

    /// 返回诊断详情。该值不应被当作翻译模板。
    pub fn detail(&self) -> String {
        match self {
            Self::InvalidRequest { reason }
            | Self::ProviderUnavailable { reason }
            | Self::Http { reason }
            | Self::Parse { reason }
            | Self::TimedOut { reason }
            | Self::RateLimit { reason, .. }
            | Self::PromptTooLong { reason }
            | Self::MaxOutputTokens { reason } => reason.clone(),
            Self::Cancelled => "API request cancelled".to_string(),
            Self::FallbackTriggered {
                original_model,
                fallback_model,
            } => format!("{original_model} -> {fallback_model}"),
        }
    }

    /// 返回结构化翻译参数，供跨进程错误 envelope 使用。
    pub fn params_map(&self) -> serde_json::Map<String, serde_json::Value> {
        self.message_params()
            .into_iter()
            .map(|(key, value)| (key.to_string(), serde_json::Value::String(value)))
            .collect()
    }

    /// 返回用于 UI 翻译的稳定 message key。
    pub fn message_key(&self) -> &'static str {
        match self {
            Self::InvalidRequest { .. } => "errors.api.invalidRequest",
            Self::ProviderUnavailable { .. } => "errors.api.providerUnavailable",
            Self::Http { .. } => "errors.api.http",
            Self::Parse { .. } => "errors.api.parse",
            Self::Cancelled => "errors.api.cancelled",
            Self::TimedOut { .. } => "errors.api.timedOut",
            Self::RateLimit { .. } => "errors.api.rateLimit",
            Self::PromptTooLong { .. } => "errors.api.promptTooLong",
            Self::MaxOutputTokens { .. } => "errors.api.maxOutputTokens",
            Self::FallbackTriggered { .. } => "errors.api.fallbackTriggered",
        }
    }

    /// 返回适合翻译模板的动态参数；原始 reason 仅作为诊断 detail。
    pub fn message_params(&self) -> Vec<(&'static str, String)> {
        match self {
            Self::InvalidRequest { reason }
            | Self::ProviderUnavailable { reason }
            | Self::Http { reason }
            | Self::Parse { reason }
            | Self::TimedOut { reason }
            | Self::RateLimit { reason, .. }
            | Self::PromptTooLong { reason }
            | Self::MaxOutputTokens { reason } => vec![("reason", reason.clone())],
            Self::Cancelled => Vec::new(),
            Self::FallbackTriggered {
                original_model,
                fallback_model,
            } => vec![
                ("originalModel", original_model.clone()),
                ("fallbackModel", fallback_model.clone()),
            ],
        }
    }

    /// 使用统一 catalog 按 locale 渲染用户可见错误。
    pub fn localized_message(&self, locale: poem_i18n::Locale) -> String {
        let catalog = poem_i18n::I18nCatalog::builtin();
        let message_params = self.message_params();
        let params = message_params
            .iter()
            .map(|(key, value)| (*key, value.as_str()))
            .collect::<Vec<_>>();
        catalog.t_with_params(locale, self.message_key(), &params)
    }

    /// 判断是否可重试。
    ///
    /// `self` 是 API 错误；返回值表示该错误是否适合自动重试。
    /// RateLimit、临时 Http、ProviderUnavailable 和 TimedOut 错误可重试。
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            ApiError::RateLimit { .. }
                | ApiError::Http { .. }
                | ApiError::ProviderUnavailable { .. }
                | ApiError::TimedOut { .. }
        ) && !crate::errors::is_billing_error(self)
            && !matches!(
                self,
                ApiError::Http { reason }
                    if reason.contains("HTTP 400")
                        || reason.contains("HTTP 401")
                        || reason.contains("HTTP 403")
                        || reason.contains("HTTP 404")
                        || reason.contains("HTTP 405")
                        || reason.contains("HTTP 406")
                        || reason.contains("HTTP 409")
                        || reason.contains("HTTP 415")
                        || reason.contains("HTTP 422")
            )
    }

    /// 判断是否 prompt 过长。
    ///
    /// `self` 是 API 错误；返回值表示该错误是否因 prompt 超过上下文窗口限制。
    /// 检测到该错误时应触发 compact 后重试。
    pub fn is_prompt_too_long(&self) -> bool {
        matches!(self, ApiError::PromptTooLong { .. })
    }

    /// 判断是否达到最大输出 token 限制。
    ///
    /// `self` 是 API 错误；返回值表示该错误是否因输出 token 数达到上限。
    pub fn is_max_output_tokens(&self) -> bool {
        matches!(self, ApiError::MaxOutputTokens { .. })
    }
}

/// 模型 usage 信息。
///
/// 该结构保存输入和输出 token 计数，用于后续预算和 telemetry 对照。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Usage {
    /// 输入 token 数。
    pub input_tokens: u64,
    /// 输出 token 数。
    pub output_tokens: u64,
    /// 缓存创建 token 数。
    pub cache_creation_tokens: u64,
    /// 缓存读取 token 数。
    pub cache_read_tokens: u64,
}

impl Usage {
    /// 返回总 token 数。
    ///
    /// `self` 是 usage 记录；返回值是输入与输出 token 之和。
    /// 该函数没有副作用，也不会失败。
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

/// 模型请求。
///
/// 该结构是 provider 的稳定输入，不包含 API key 或网络客户端。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    /// 当前会话 ID。
    pub session_id: SessionId,
    /// 模型名称。
    pub model: String,
    /// 当路由跨越多个提供商时，由路由策略选中的提供商。
    pub provider_hint: Option<String>,
    /// 输入消息。
    pub messages: Vec<Message>,
    /// 最大输出 token 数。
    pub max_tokens: usize,
    /// 采样温度（0.0-1.0）。
    pub temperature: Option<f32>,
    /// 推理 effort 覆盖。
    pub effort: Option<ModelEffort>,
    /// 系统提示文本。
    pub system_prompt: Option<String>,
    /// 结构化系统提示块（对齐 TS `SystemPromptBlock[]`）。
    ///
    /// 当设置时，优先于 `system_prompt` 字段，渲染为 system 数组而非字符串。
    /// 每个块可独立携带 `cache_control` 标记以启用 prompt caching。
    pub system_blocks: Vec<SystemPromptBlock>,
    /// 可用工具定义列表。
    pub tools: Vec<ToolDefinition>,
    /// Anthropic 服务端工具 schema（如 `web_search_20250305`），对齐 TS `extraToolSchemas`。
    pub extra_anthropic_tools: Vec<serde_json::Value>,
    /// 结构化输出格式 JSON。
    ///
    /// 对齐 TS `outputFormat`，会被 provider 序列化到 `output_config.format`。
    pub output_format_json: Option<String>,
    /// 查询来源。
    ///
    /// 对齐 TS `querySource`，用于请求元数据、日志和缓存边界。
    pub query_source: Option<String>,
    /// 是否为非交互式会话。
    pub is_non_interactive_session: bool,
    /// 是否追加过 system prompt。
    pub has_append_system_prompt: bool,
    /// MCP 工具名称列表。
    pub mcp_tools: Vec<String>,
    /// 是否使用流式响应。
    pub stream: bool,
    /// 可选取消令牌。
    pub cancellation_token: Option<ApiCancellationToken>,
    /// 传播到 provider HTTP 请求的、已验证的 W3C 上下文。
    pub trace_context: Option<RequestTraceContext>,
    /// Extended thinking 配置。
    ///
    /// 对齐 TS `utils/thinking.ts`，启用后模型会返回 thinking 内容块。
    pub thinking_config: crate::thinking::ThinkingConfig,
    /// 此调用是否应请求官方快速推理层。
    pub fast_mode: bool,
}

/// 发往模型请求的、已验证的 W3C 跟踪标头。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestTraceContext {
    traceparent: String,
    tracestate: Option<String>,
}

impl RequestTraceContext {
    pub fn new(
        traceparent: impl Into<String>,
        tracestate: impl Into<String>,
    ) -> Result<Self, ApiError> {
        let traceparent = traceparent.into();
        let parts = traceparent.split('-').collect::<Vec<_>>();
        let valid_traceparent = parts.len() == 4
            && parts[0] == "00"
            && parts[1].len() == 32
            && parts[2].len() == 16
            && parts[3].len() == 2
            && parts[1].bytes().all(|byte| byte.is_ascii_hexdigit())
            && parts[2].bytes().all(|byte| byte.is_ascii_hexdigit())
            && parts[3].bytes().all(|byte| byte.is_ascii_hexdigit())
            && parts[1] != "00000000000000000000000000000000"
            && parts[2] != "0000000000000000";
        if !valid_traceparent || reqwest::header::HeaderValue::from_str(&traceparent).is_err() {
            return Err(ApiError::InvalidRequest {
                reason: t_with_params("api.invalidW3cTraceparent", &[]),
            });
        }

        let tracestate = tracestate.into();
        let tracestate = if tracestate.is_empty() {
            None
        } else {
            reqwest::header::HeaderValue::from_str(&tracestate).map_err(|_| {
                ApiError::InvalidRequest {
                    reason: t_with_params("api.tracestateCannotEncodeAsHttpHeader", &[]),
                }
            })?;
            Some(tracestate)
        };
        Ok(Self {
            traceparent,
            tracestate,
        })
    }

    pub fn traceparent(&self) -> &str {
        &self.traceparent
    }

    pub fn tracestate(&self) -> Option<&str> {
        self.tracestate.as_deref()
    }
}

/// 模型推理 effort 覆盖。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelEffort {
    /// 命名 effort 级别。
    Level(String),
    /// 数值 effort。
    Numeric(i64),
}

/// 根据 TS `resolveAppliedEffort` 规则解析实际发送给 API 的 effort。
///
/// 优先级为 `POEM_CODE_EFFORT_LEVEL` -> 请求中的 effort -> 模型默认值。
/// `POEM_CODE_EFFORT_LEVEL=unset|auto` 会显式禁止发送 effort。当前 Rust 还没有
/// TS 侧订阅态、GrowthBook、ANT 模型覆盖等上下文，因此模型默认值保持保守的 `None`。
pub fn resolve_applied_effort(
    model: &str,
    request_effort: Option<&ModelEffort>,
) -> Option<ModelEffort> {
    resolve_applied_effort_with_env(
        model,
        request_effort,
        env::var("POEM_CODE_EFFORT_LEVEL").ok(),
    )
}

fn resolve_applied_effort_with_env(
    model: &str,
    request_effort: Option<&ModelEffort>,
    env_override: Option<String>,
) -> Option<ModelEffort> {
    let env_override = parse_effort_env_override(env_override.as_deref());
    if matches!(env_override, EffortEnvOverride::Unset) {
        return None;
    }

    let resolved = match env_override {
        EffortEnvOverride::Value(effort) => Some(effort),
        EffortEnvOverride::NoOverride => request_effort
            .cloned()
            .or_else(|| default_effort_for_model(model)),
        EffortEnvOverride::Unset => None,
    };

    match resolved {
        Some(ModelEffort::Level(level)) if level == "max" && !model_supports_max_effort(model) => {
            Some(ModelEffort::Level("high".to_string()))
        }
        other => other,
    }
}

enum EffortEnvOverride {
    NoOverride,
    Unset,
    Value(ModelEffort),
}

fn parse_effort_env_override(value: Option<&str>) -> EffortEnvOverride {
    let Some(value) = value else {
        return EffortEnvOverride::NoOverride;
    };
    let normalized = value.to_lowercase();
    if normalized == "unset" || normalized == "auto" {
        return EffortEnvOverride::Unset;
    }
    parse_model_effort_value(value)
        .map(EffortEnvOverride::Value)
        .unwrap_or(EffortEnvOverride::NoOverride)
}

fn parse_model_effort_value(value: &str) -> Option<ModelEffort> {
    if value.is_empty() {
        return None;
    }
    let normalized = value.to_lowercase();
    if matches!(normalized.as_str(), "low" | "medium" | "high" | "max") {
        return Some(ModelEffort::Level(normalized));
    }
    parse_int_prefix(&normalized).map(ModelEffort::Numeric)
}

fn parse_int_prefix(value: &str) -> Option<i64> {
    let mut chars = value.char_indices();
    let mut end = 0;
    if let Some((_, first)) = chars.next() {
        if first == '+' || first == '-' || first.is_ascii_digit() {
            end = first.len_utf8();
        } else {
            return None;
        }
    }
    for (index, ch) in chars {
        if ch.is_ascii_digit() {
            end = index + ch.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 || value[..end].chars().all(|ch| ch == '+' || ch == '-') {
        return None;
    }
    value[..end].parse::<i64>().ok()
}

fn default_effort_for_model(_model: &str) -> Option<ModelEffort> {
    None
}

fn model_supports_max_effort(model: &str) -> bool {
    model.to_lowercase().contains("opus-4-6")
}

/// API 请求取消令牌。
///
/// 该类型位于 poem-api，避免 provider 层反向依赖 poem-core。
#[derive(Debug, Clone, Default)]
pub struct ApiCancellationToken {
    cancelled: Arc<AtomicBool>,
    /// 是否因“长时间无进展”被系统超时取消（区别于用户主动取消）。
    timed_out: Arc<AtomicBool>,
}

impl ApiCancellationToken {
    /// 创建未取消令牌。
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            timed_out: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 创建已取消令牌。
    pub fn cancelled() -> Self {
        let token = Self::new();
        token.cancel();
        token
    }

    /// 请求取消。
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// 因长时间无进展而超时取消：先标记原因再取消，保证观察到取消时原因已可读。
    pub fn cancel_timed_out(&self) {
        self.timed_out.store(true, Ordering::SeqCst);
        self.cancel();
    }

    /// 是否因超时被取消。
    pub fn is_timed_out(&self) -> bool {
        self.timed_out.load(Ordering::SeqCst)
    }

    /// 判断是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// 等待取消。
    pub async fn cancelled_future(&self) {
        while !self.is_cancelled() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl PartialEq for ApiCancellationToken {
    fn eq(&self, other: &Self) -> bool {
        self.is_cancelled() == other.is_cancelled()
    }
}

impl Eq for ApiCancellationToken {}

/// 工具定义。
///
/// 描述一个可供模型调用的工具，用于构造 Anthropic 兼容的 tools 参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDefinition {
    /// 工具名称。
    pub name: String,
    /// 工具描述。
    pub description: String,
    /// 输入参数 JSON Schema 文本。
    pub input_schema_json: String,
    /// 是否延迟加载工具 schema。
    pub defer_loading: bool,
    /// 缓存控制。
    ///
    /// 对齐 TS `BetaToolWithExtras.cache_control`，标记工具定义的缓存策略。
    /// Anthropic 服务端 prompt caching 在工具列表的最后一个工具上添加此标记。
    pub cache_control: Option<CacheControl>,
}

impl ToolDefinition {
    /// 构造工具定义。
    ///
    /// `name` 是工具名称；`description` 是工具描述；`input_schema_json` 是 JSON Schema。
    /// 返回值只保存字段，不校验 JSON 合法性。
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        input_schema_json: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            input_schema_json: input_schema_json.into(),
            defer_loading: false,
            cache_control: None,
        }
    }

    /// 设置是否延迟加载工具 schema。
    ///
    /// TS 在 `shouldDefer` 或 MCP 工具命中 `isDeferredTool()` 时向 Anthropic 工具定义写入
    /// `defer_loading: true`。默认 false，保持普通工具请求体不变。
    pub fn with_defer_loading(mut self, defer_loading: bool) -> Self {
        self.defer_loading = defer_loading;
        self
    }

    /// 设置缓存控制。
    ///
    /// 对齐 TS `BetaToolWithExtras.cache_control`，在工具列表末尾的工具上
    /// 添加 `cache_control` 标记以启用 prompt caching。
    pub fn with_cache_control(mut self, cache_control: CacheControl) -> Self {
        self.cache_control = Some(cache_control);
        self
    }
}

impl ModelRequest {
    /// 构造模型请求。
    ///
    /// `session_id` 是当前会话；`model` 是模型名称；`messages` 是输入消息列表。
    /// 返回值不发送网络请求、不读取密钥。
    /// 当模型名为空或消息列表为空时返回 `ApiError::InvalidRequest`。
    pub fn new(
        session_id: SessionId,
        model: impl Into<String>,
        messages: Vec<Message>,
    ) -> Result<Self, ApiError> {
        let model = model.into();
        if model.trim().is_empty() {
            return Err(ApiError::InvalidRequest {
                reason: t_with_params("api.modelNameCannotBeEmpty", &[]),
            });
        }
        if messages.is_empty() {
            return Err(ApiError::InvalidRequest {
                reason: t_with_params("api.messageListCannotBeEmpty", &[]),
            });
        }
        Ok(Self {
            session_id,
            model,
            provider_hint: None,
            messages,
            max_tokens: DEFAULT_MAX_TOKENS,
            temperature: None,
            effort: None,
            system_prompt: None,
            system_blocks: Vec::new(),
            tools: Vec::new(),
            extra_anthropic_tools: Vec::new(),
            output_format_json: None,
            query_source: None,
            is_non_interactive_session: false,
            has_append_system_prompt: false,
            mcp_tools: Vec::new(),
            stream: true,
            cancellation_token: None,
            trace_context: None,
            thinking_config: crate::thinking::ThinkingConfig::default(),
            fast_mode: false,
        })
    }

    /// 设置最大输出 token 数。
    pub fn with_max_tokens(mut self, max_tokens: usize) -> Self {
        self.max_tokens = max_tokens;
        self
    }

    /// 将此请求绑定到路由策略选定的提供商。
    pub fn with_provider_hint(mut self, provider: impl Into<String>) -> Result<Self, ApiError> {
        let provider = provider.into();
        if provider.trim().is_empty() {
            return Err(ApiError::InvalidRequest {
                reason: "model provider hint cannot be empty".to_string(),
            });
        }
        self.provider_hint = Some(provider);
        Ok(self)
    }

    /// 设置采样温度。
    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn with_trace_context(mut self, trace_context: RequestTraceContext) -> Self {
        self.trace_context = Some(trace_context);
        self
    }

    /// 设置推理 effort。
    pub fn with_effort(mut self, effort: ModelEffort) -> Self {
        self.effort = Some(effort);
        self
    }

    /// 设置系统提示。
    pub fn with_system_prompt(mut self, system_prompt: impl Into<String>) -> Self {
        self.system_prompt = Some(system_prompt.into());
        self
    }

    /// 设置结构化系统提示块。
    ///
    /// 对齐 TS `system` 数组格式，每个块可独立携带 `cache_control` 标记。
    /// 设置后优先于 `system_prompt` 字段。
    pub fn with_system_blocks(mut self, blocks: Vec<SystemPromptBlock>) -> Self {
        self.system_blocks = blocks;
        self
    }

    /// 设置可用工具列表。
    pub fn with_tools(mut self, tools: Vec<ToolDefinition>) -> Self {
        self.tools = tools;
        self
    }

    /// 追加 Anthropic 服务端工具 schema（对齐 TS `extraToolSchemas`）。
    pub fn with_extra_anthropic_tools(mut self, tools: Vec<serde_json::Value>) -> Self {
        self.extra_anthropic_tools = tools;
        self
    }

    /// 设置结构化输出格式。
    pub fn with_output_format_json(mut self, output_format_json: impl Into<String>) -> Self {
        self.output_format_json = Some(output_format_json.into());
        self
    }

    /// 设置查询来源。
    pub fn with_query_source(mut self, query_source: impl Into<String>) -> Self {
        self.query_source = Some(query_source.into());
        self
    }

    /// 设置是否为非交互式会话。
    pub fn with_non_interactive_session(mut self, is_non_interactive_session: bool) -> Self {
        self.is_non_interactive_session = is_non_interactive_session;
        self
    }

    /// 设置是否追加过 system prompt。
    pub fn with_append_system_prompt(mut self, has_append_system_prompt: bool) -> Self {
        self.has_append_system_prompt = has_append_system_prompt;
        self
    }

    /// 设置 MCP 工具名称列表。
    pub fn with_mcp_tools(mut self, mcp_tools: Vec<String>) -> Self {
        self.mcp_tools = mcp_tools;
        self
    }

    /// 设置是否流式。
    pub fn with_stream(mut self, stream: bool) -> Self {
        self.stream = stream;
        self
    }

    /// 设置取消令牌。
    pub fn with_cancellation_token(mut self, token: ApiCancellationToken) -> Self {
        self.cancellation_token = Some(token);
        self
    }

    /// 设置 Extended thinking 配置。
    ///
    /// 对齐 TS `utils/thinking.ts`，启用后模型会返回 thinking 内容块。
    pub fn with_thinking_config(mut self, config: crate::thinking::ThinkingConfig) -> Self {
        self.thinking_config = config;
        self
    }

    pub fn with_fast_mode(mut self, enabled: bool) -> Self {
        self.fast_mode = enabled;
        self
    }

    /// 判断请求是否已经取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancellation_token
            .as_ref()
            .is_some_and(ApiCancellationToken::is_cancelled)
    }
}

/// HTTP provider 配置。
///
/// 该结构保存真实 HTTP 请求所需的非敏感和敏感字段。
#[derive(Clone, PartialEq, Eq)]
pub struct HttpProviderConfig {
    /// Provider 名称。
    pub provider_name: String,
    /// HTTP base URL。
    pub base_url: String,
    /// API key。
    pub api_key: String,
    /// 请求超时时间。
    pub timeout: Duration,
    /// 最大重试次数。
    pub retry_count: u32,
    /// 重试间隔。
    pub retry_interval: Duration,
}

/// 手写 `Debug`：`api_key` 不输出明文。
impl std::fmt::Debug for HttpProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpProviderConfig")
            .field("provider_name", &self.provider_name)
            .field("base_url", &self.base_url)
            .field(
                "api_key",
                &if self.api_key.is_empty() {
                    ""
                } else {
                    "<redacted>"
                },
            )
            .field("timeout", &self.timeout)
            .field("retry_count", &self.retry_count)
            .field("retry_interval", &self.retry_interval)
            .finish()
    }
}

impl HttpProviderConfig {
    /// 构造 HTTP provider 配置。
    ///
    /// `provider_name` 是展示名称；`base_url` 是 HTTP endpoint；`api_key` 是认证密钥；
    /// `timeout` 是请求超时。返回值只保存配置，不发起网络请求。
    pub fn new(
        provider_name: impl Into<String>,
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, ApiError> {
        Self::with_retry(
            provider_name,
            base_url,
            api_key,
            timeout,
            10,
            Duration::from_millis(5000),
        )
    }

    /// 构造带重试配置的 HTTP provider 配置。
    ///
    /// `retry_count` 是最大重试次数；`retry_interval` 是重试间隔。
    pub fn with_retry(
        provider_name: impl Into<String>,
        base_url: impl Into<String>,
        api_key: impl Into<String>,
        timeout: Duration,
        retry_count: u32,
        retry_interval: Duration,
    ) -> Result<Self, ApiError> {
        let provider_name = provider_name.into();
        let base_url = base_url.into();
        let api_key = api_key.into();
        if provider_name.trim().is_empty() {
            return Err(ApiError::InvalidRequest {
                reason: t_with_params("api.providerNameCannotBeEmpty", &[]),
            });
        }
        if !base_url.starts_with("http://") && !base_url.starts_with("https://") {
            return Err(ApiError::ProviderUnavailable {
                reason: t_with_params("api.httpProviderRequiresHttpEndpoint", &[]),
            });
        }
        if api_key.trim().is_empty() {
            return Err(ApiError::InvalidRequest {
                reason: t_with_params("api.apiKeyCannotBeEmpty", &[]),
            });
        }
        Ok(Self {
            provider_name,
            base_url,
            api_key,
            timeout,
            retry_count,
            retry_interval,
        })
    }

    /// 渲染脱敏摘要。
    ///
    /// 返回值用于诊断，不包含 API key 明文。
    pub fn render_redacted(&self) -> String {
        format!(
            "provider={};base_url={};api_key=<redacted>",
            self.provider_name, self.base_url
        )
    }
}

/// 模型流式响应。
///
/// 该结构保存第一阶段 mock provider 产出的事件、usage 和停止原因。
/// 新增 stop_reason 字段以支持旧实现 query.ts 中的 stop_reason 处理逻辑。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelStreamResponse {
    /// 查询事件。
    pub events: Vec<QueryEvent>,
    /// usage 信息。
    pub usage: Usage,
    /// 模型停止原因。
    ///
    /// 对应 Anthropic API 返回的 stop_reason 字段。
    /// 当值为 Some("tool_use") 时表示模型请求工具调用，
    /// 当值为 Some("end_turn") 时表示模型正常结束，
    /// 当值为 Some("max_tokens") 时表示输出达到最大 token 限制。
    pub stop_reason: Option<String>,
}

/// 模型 provider 抽象。
///
/// 该 trait 让真实 provider 和 mock provider 共享边界；当前使用同步接口便于第一阶段测试。
/// Provider 解析模型响应时产生的实时事件。
///
/// `Query` 保持既有文本、思考及错误事件语义；工具调用组装事件只描述模型输出的
/// 协议状态，不表示工具已经通过权限检查或开始执行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelStreamEvent {
    /// 既有公开查询事件。
    Query(QueryEvent),
    /// Provider 开始组装一个工具调用。
    ToolCallStarted {
        /// Provider 响应内稳定的工具调用序号。
        index: usize,
        /// Provider 返回的工具调用 ID。
        id: String,
        /// Provider 返回的工具名称。
        name: String,
    },
    /// Provider 返回一段工具 JSON 参数。
    ToolCallInputDelta {
        /// 与 `ToolCallStarted` 相同的调用序号。
        index: usize,
        /// 原始 JSON 文本增量，未进行补全或替换。
        partial_json: String,
    },
    /// Provider 已确认一个完整工具调用。
    ToolCallFinished {
        /// 与前述事件相同的调用序号。
        index: usize,
        /// 经过 ID、名称和完整 JSON object 校验的 ToolUse。
        tool_use: ToolUse,
    },
}

pub type ModelEventCallback<'a> = Box<dyn FnMut(&ModelStreamEvent) + Send + 'a>;

pub trait ModelProvider {
    /// 返回 provider 名称。
    ///
    /// 返回值用于诊断和 golden 对照。
    /// 该函数没有副作用，也不会失败。
    fn name(&self) -> &'static str;

    /// 执行流式请求。
    ///
    /// `request` 是模型请求；返回值是稳定事件集合和 usage。
    /// 当前 mock 实现不连接网络；真实 provider 后续将替换为 async streaming。
    /// 当请求不合法或 provider 不可用时返回 `ApiError`。
    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError>;

    /// 在解析事件的同时执行请求并传递事件。
    /// 仅提供完整响应的提供商通过此默认实现保持兼容。
    fn stream_message_with_callback(
        &self,
        request: ModelRequest,
        callback: &mut ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let response = self.stream_message(request)?;
        for event in &response.events {
            callback(&ModelStreamEvent::Query(event.clone()));
        }
        Ok(response)
    }
}

/// 真实 HTTP 模型 provider。
///
/// 该 provider 使用 reqwest 发起 HTTP 请求，支持连接池、SSE 流式响应和自动重试。
#[derive(Debug, Clone)]
pub struct HttpModelProvider {
    /// reqwest HTTP 客户端（含连接池）。
    client: reqwest::Client,
    /// HTTP provider 配置。
    config: HttpProviderConfig,
}

impl HttpModelProvider {
    /// 创建 HTTP 模型 provider。
    ///
    /// `config` 是已经校验过的 HTTP 配置；返回值不立即连接网络。
    pub fn new(config: HttpProviderConfig) -> Result<Self, ApiError> {
        let mut client_builder = reqwest::Client::builder()
            .timeout(config.timeout)
            .pool_max_idle_per_host(4);
        if provider::is_loopback_base_url(&config.base_url) {
            client_builder = client_builder.no_proxy();
        }
        let client = client_builder
            .build()
            .map_err(|e| ApiError::ProviderUnavailable {
                reason: t_with_params("api.createHttpClientFailed", &[("error", &e.to_string())]),
            })?;
        Ok(Self { client, config })
    }

    /// 使用已有的 reqwest::Client 创建 provider。
    ///
    /// `client` 是预配置的 HTTP 客户端；`config` 是 provider 配置。
    pub fn with_client(client: reqwest::Client, config: HttpProviderConfig) -> Self {
        Self { client, config }
    }

    /// 返回配置脱敏摘要。
    ///
    /// 返回值不包含 API key 明文。
    pub fn render_redacted_config(&self) -> String {
        self.config.render_redacted()
    }

    /// 发送 POST 请求并自动重试。
    async fn send_post_with_retry(
        &self,
        url: &str,
        body: &str,
        request: &ModelRequest,
    ) -> Result<(reqwest::Response, Vec<QueryEvent>), ApiError> {
        let max_retries = self.config.retry_count;
        let initial_backoff = self.config.retry_interval;
        let mut backoff = initial_backoff;
        let max_backoff = Duration::from_secs(60);

        let mut last_error = None;
        let mut retry_events = Vec::new();

        for attempt in 0..=max_retries {
            if request.is_cancelled() {
                return Err(ApiError::Cancelled);
            }
            let mut request_builder = self
                .client
                .post(url)
                .header("Authorization", format!("Bearer {}", self.config.api_key))
                .header("Content-Type", "application/json")
                .header("Accept", "text/event-stream, application/json");
            if let Some(trace_context) = request.trace_context.as_ref() {
                request_builder =
                    request_builder.header("traceparent", trace_context.traceparent());
                if let Some(tracestate) = trace_context.tracestate() {
                    request_builder = request_builder.header("tracestate", tracestate);
                }
            }
            let response =
                api_select_or_cancel(request_builder.body(body.to_string()).send(), request)
                    .await?;

            match response {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    if status == 429 {
                        // 速率限制：解析 Retry-After 并退避
                        let retry_after = resp
                            .headers()
                            .get("retry-after")
                            .and_then(|v| v.to_str().ok())
                            .and_then(|v| v.trim().parse::<u64>().ok());
                        let wait = retry_after.map(Duration::from_secs).unwrap_or(backoff);
                        if attempt < max_retries {
                            tracing::warn!(
                                "HTTP 429, retry {}/{} after {:?}",
                                attempt + 1,
                                max_retries,
                                wait
                            );
                            retry_events.push(QueryEvent::Transition {
                                reason: format!(
                                    "api_retry: provider={} retry={}/{} wait_ms={} error=HTTP {status}",
                                    self.config.provider_name,
                                    attempt + 1,
                                    max_retries,
                                    wait.as_millis()
                                ),
                                attempt: Some(attempt + 1),
                            });
                            api_sleep_or_cancel(wait, request).await?;
                            backoff = std::cmp::min(
                                Duration::from_secs_f64(backoff.as_secs_f64() * 2.0),
                                max_backoff,
                            );
                            continue;
                        }
                        return Err(ApiError::RateLimit {
                            reason: format!("HTTP {status}"),
                            retry_after_seconds: retry_after,
                        });
                    }
                    if (500..600).contains(&status) {
                        if attempt < max_retries {
                            tracing::warn!(
                                "HTTP {status}, retry {}/{} after {:?}",
                                attempt + 1,
                                max_retries,
                                backoff
                            );
                            retry_events.push(QueryEvent::Transition {
                                reason: format!(
                                    "api_retry: provider={} retry={}/{} wait_ms={} error=HTTP {status}",
                                    self.config.provider_name,
                                    attempt + 1,
                                    max_retries,
                                    backoff.as_millis()
                                ),
                                attempt: Some(attempt + 1),
                            });
                            api_sleep_or_cancel(backoff, request).await?;
                            backoff = std::cmp::min(
                                Duration::from_secs_f64(backoff.as_secs_f64() * 2.0),
                                max_backoff,
                            );
                            continue;
                        }
                        return Err(ApiError::Http {
                            reason: format!("HTTP {status}"),
                        });
                    }
                    if !(200..300).contains(&status) {
                        let error_body = api_select_or_cancel(resp.text(), request)
                            .await?
                            .unwrap_or_default();
                        // 检测 prompt_too_long
                        if streaming::is_prompt_too_long_error(&error_body) {
                            return Err(ApiError::PromptTooLong { reason: error_body });
                        }
                        return Err(ApiError::Http {
                            reason: format!("HTTP {status}: {error_body}"),
                        });
                    }
                    return Ok((resp, retry_events));
                }
                Err(e) => {
                    let is_timeout = e.is_timeout();
                    let is_connect = e.is_connect();
                    if attempt < max_retries {
                        tracing::warn!(
                            "HTTP request failed (timeout={is_timeout}, connect={is_connect}), retry {}/{} after {:?}: {e}",
                            attempt + 1,
                            max_retries,
                            backoff
                        );
                        retry_events.push(QueryEvent::Transition {
                            reason: format!(
                                "api_retry: provider={} retry={}/{} wait_ms={} error={}",
                                self.config.provider_name,
                                attempt + 1,
                                max_retries,
                                backoff.as_millis(),
                                e
                            ),
                            attempt: Some(attempt + 1),
                        });
                        api_sleep_or_cancel(backoff, request).await?;
                        backoff = std::cmp::min(
                            Duration::from_secs_f64(backoff.as_secs_f64() * 2.0),
                            max_backoff,
                        );
                        last_error = Some(e);
                        continue;
                    }
                    if is_timeout {
                        return Err(ApiError::TimedOut {
                            reason: t_with_params(
                                "api.requestTimedOut",
                                &[("error", &e.to_string())],
                            ),
                        });
                    }
                    return Err(ApiError::Http {
                        reason: t_with_params(
                            "api.httpRequestFailed",
                            &[("error", &e.to_string())],
                        ),
                    });
                }
            }
        }

        // 不应到达此处，但作为安全回退
        Err(last_error
            .map(|e| ApiError::Http {
                reason: t_with_params("api.retriesExhausted", &[("error", &e.to_string())]),
            })
            .unwrap_or_else(|| ApiError::ProviderUnavailable {
                reason: t_with_params("api.retriesExhaustedNoError", &[]),
            }))
    }
}

/// SSE 事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    /// 事件类型（来自 event: 行）。
    pub event: Option<String>,
    /// 数据字段（可能跨多行 data: 合并）。
    pub data: String,
}

/// 从 reqwest 字节流解析 SSE 事件。
///
/// `stream` 是 reqwest 的 bytes_stream()；返回值是解析后的 SSE 事件流。
/// 支持 multi-line data 字段和 `[DONE]` 终止符。
pub async fn parse_sse_stream(
    stream: impl Stream<Item = Result<Bytes, reqwest::Error>> + Unpin,
) -> Result<Vec<SseEvent>, ApiError> {
    let mut events = Vec::new();
    let mut current_event: Option<String> = None;
    let mut current_data: Vec<String> = Vec::new();
    let mut buffer = String::new();
    let mut utf8 = crate::streaming::Utf8StreamDecoder::default();

    let mut stream = Box::pin(stream);

    while let Some(chunk_result) = stream.next().await {
        let chunk = chunk_result.map_err(|e| ApiError::Http {
            reason: t_with_params("api.readSseStreamFailed", &[("error", &e.to_string())]),
        })?;

        utf8.push(&chunk, &mut buffer)?;

        // 按行处理 buffer
        while let Some(newline_pos) = buffer.find('\n') {
            let line = buffer[..newline_pos].trim_end_matches('\r').to_string();
            buffer = buffer[newline_pos + 1..].to_string();

            if line.is_empty() {
                // 空行 = 事件边界
                if !current_data.is_empty() {
                    let data = current_data.join("\n");
                    if data != "[DONE]" {
                        events.push(SseEvent {
                            event: current_event.clone(),
                            data,
                        });
                    }
                    current_event = None;
                    current_data.clear();
                }
            } else if let Some(event_type) = line.strip_prefix("event:") {
                current_event = Some(event_type.trim().to_string());
            } else if let Some(data_value) = line.strip_prefix("data:") {
                current_data.push(data_value.trim_start().to_string());
            }
            // 忽略 id:, retry:, 注释行 (:)
        }
    }

    utf8.finish()?;

    // 处理 buffer 中剩余的数据
    if !current_data.is_empty() {
        let data = current_data.join("\n");
        if data != "[DONE]" {
            events.push(SseEvent {
                event: current_event,
                data,
            });
        }
    }

    Ok(events)
}

/// 从 reqwest 字节流解析 SSE 事件，并支持取消。
pub async fn parse_sse_stream_with_cancel(
    stream: impl Stream<Item = Result<Bytes, reqwest::Error>> + Unpin,
    request: &ModelRequest,
) -> Result<Vec<SseEvent>, ApiError> {
    let mut events = Vec::new();
    let mut current_event: Option<String> = None;
    let mut current_data: Vec<String> = Vec::new();
    let mut buffer = String::new();
    let mut utf8 = crate::streaming::Utf8StreamDecoder::default();

    let mut stream = Box::pin(stream);

    loop {
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        let Some(chunk_result) = api_select_or_cancel(stream.next(), request).await? else {
            break;
        };
        let chunk = chunk_result.map_err(|e| ApiError::Http {
            reason: t_with_params("api.readSseStreamFailed", &[("error", &e.to_string())]),
        })?;

        utf8.push(&chunk, &mut buffer)?;

        while let Some(newline_pos) = buffer.find('\n') {
            let line = buffer[..newline_pos].trim_end_matches('\r').to_string();
            buffer = buffer[newline_pos + 1..].to_string();

            if line.is_empty() {
                if !current_data.is_empty() {
                    let data = current_data.join("\n");
                    if data != "[DONE]" {
                        events.push(SseEvent {
                            event: current_event.clone(),
                            data,
                        });
                    }
                    current_event = None;
                    current_data.clear();
                }
            } else if let Some(event_type) = line.strip_prefix("event:") {
                current_event = Some(event_type.trim().to_string());
            } else if let Some(data_value) = line.strip_prefix("data:") {
                current_data.push(data_value.trim_start().to_string());
            }
        }
    }

    utf8.finish()?;

    if !current_data.is_empty() {
        let data = current_data.join("\n");
        if data != "[DONE]" {
            events.push(SseEvent {
                event: current_event,
                data,
            });
        }
    }

    Ok(events)
}

/// 从 reqwest 字节流解析 SSE 事件，支持取消和 idle watchdog。
///
/// 对齐 TS `STREAM_IDLE_TIMEOUT_MS`，当流在指定时间内未收到任何 chunk 时
/// 返回 `ApiError::TimedOut` 错误，触发上层回退到非流式请求。
pub async fn parse_sse_stream_with_watchdog(
    stream: impl Stream<Item = Result<Bytes, reqwest::Error>> + Unpin,
    request: &ModelRequest,
    watchdog_config: &streaming::StreamIdleWatchdogConfig,
) -> Result<Vec<SseEvent>, ApiError> {
    let mut events = Vec::new();
    let mut current_event: Option<String> = None;
    let mut current_data: Vec<String> = Vec::new();
    let mut buffer = String::new();
    let mut utf8 = crate::streaming::Utf8StreamDecoder::default();

    let mut stream = Box::pin(stream);

    loop {
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }

        // 带超时的 chunk 读取：如果 watchdog 启用，对每个 chunk 设置 idle 超时
        let chunk_result = if watchdog_config.enabled {
            let idle_timeout = watchdog_config.idle_timeout_duration();
            tokio::select! {
                chunk = stream.next() => chunk,
                _ = tokio::time::sleep(idle_timeout) => {
                    tracing::warn!(
                        "Stream idle timeout: no chunks received for {}s",
                        watchdog_config.idle_timeout_ms / 1000
                    );
                    return Err(ApiError::TimedOut {
                        reason: format!(
                            "Stream idle timeout - no chunks received for {} seconds",
                            watchdog_config.idle_timeout_ms / 1000
                        ),
                    });
                }
            }
        } else {
            stream.next().await
        };

        let chunk_result: Option<Result<Bytes, reqwest::Error>> = chunk_result;

        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }

        let Some(chunk_result) = chunk_result else {
            break;
        };

        let chunk = chunk_result.map_err(|e| ApiError::Http {
            reason: t_with_params("api.readSseStreamFailed", &[("error", &e.to_string())]),
        })?;

        utf8.push(&chunk, &mut buffer)?;

        while let Some(newline_pos) = buffer.find('\n') {
            let line = buffer[..newline_pos].trim_end_matches('\r').to_string();
            buffer = buffer[newline_pos + 1..].to_string();

            if line.is_empty() {
                if !current_data.is_empty() {
                    let data = current_data.join("\n");
                    if data != "[DONE]" {
                        events.push(SseEvent {
                            event: current_event.clone(),
                            data,
                        });
                    }
                    current_event = None;
                    current_data.clear();
                }
            } else if let Some(event_type) = line.strip_prefix("event:") {
                current_event = Some(event_type.trim().to_string());
            } else if let Some(data_value) = line.strip_prefix("data:") {
                current_data.push(data_value.trim_start().to_string());
            }
        }
    }

    utf8.finish()?;

    if !current_data.is_empty() {
        let data = current_data.join("\n");
        if data != "[DONE]" {
            events.push(SseEvent {
                event: current_event,
                data,
            });
        }
    }

    Ok(events)
}

async fn api_sleep_or_cancel(duration: Duration, request: &ModelRequest) -> Result<(), ApiError> {
    if let Some(token) = &request.cancellation_token {
        tokio::select! {
            _ = tokio::time::sleep(duration) => Ok(()),
            _ = token.cancelled_future() => Err(ApiError::Cancelled),
        }
    } else {
        tokio::time::sleep(duration).await;
        Ok(())
    }
}

async fn api_select_or_cancel<F, T>(future: F, request: &ModelRequest) -> Result<T, ApiError>
where
    F: std::future::Future<Output = T>,
{
    if let Some(token) = &request.cancellation_token {
        tokio::select! {
            output = future => Ok(output),
            _ = token.cancelled_future() => Err(ApiError::Cancelled),
        }
    } else {
        Ok(future.await)
    }
}

impl HttpModelProvider {
    fn uses_openai_compatible_format(&self) -> bool {
        provider::is_openai_compatible_provider(&self.config.provider_name)
            || self
                .config
                .base_url
                .to_ascii_lowercase()
                .contains("/v1/chat/completions")
    }

    async fn stream_openai_compatible_message_async(
        &self,
        request: ModelRequest,
    ) -> Result<ModelStreamResponse, ApiError> {
        let provider = provider::RealModelProvider::new(provider::RealProviderConfig {
            provider_name: self.config.provider_name.clone(),
            base_url: self.config.base_url.clone(),
            api_key: self.config.api_key.clone(),
            model: request.model.clone(),
            timeout: self.config.timeout,
            max_retries: self.config.retry_count,
            retry_interval: self.config.retry_interval,
            max_tokens: request.max_tokens as u32,
            ..Default::default()
        })?;
        provider.stream_message_async(request).await
    }

    /// 异步执行流式请求的内部实现。
    async fn stream_message_async(
        &self,
        request: ModelRequest,
    ) -> Result<ModelStreamResponse, ApiError> {
        if self.uses_openai_compatible_format() {
            return self.stream_openai_compatible_message_async(request).await;
        }

        let url = provider::messages_endpoint_from_base_url(&self.config.base_url);
        let body = render_request_body(&request);

        let (response, retry_events) = self.send_post_with_retry(&url, &body, &request).await?;
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }

        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        let is_stream = content_type.contains("text/event-stream");

        let (events, usage, stop_reason) = if is_stream {
            let session_id = request.session_id.clone();
            let stream = response.bytes_stream();
            let sse_events = parse_sse_stream_with_cancel(stream, &request).await?;

            // 使用 SseStreamParser 正确处理多 tool_use 块
            let mut parser = streaming::SseStreamParser::new(session_id);
            for event in &sse_events {
                // 将 lib::SseEvent 转换为 streaming::SseEvent
                let event_type = event
                    .event
                    .as_deref()
                    .map(streaming::SseEventType::from_str)
                    .unwrap_or_else(|| streaming::SseEventType::Unknown("data".to_string()));
                let streaming_event = streaming::SseEvent {
                    event_type,
                    data: event.data.clone(),
                };
                parser.process_event(&streaming_event)?;
            }

            let mut all_events = parser.take_events();

            // 从 parser 提取 usage 信息
            let parsed_usage = parser.usage().clone();

            // 从 parser 获取 stop_reason：有 tool_use 则 tool_use，否则 end_turn
            let parsed_stop_reason = parser
                .stop_reason()
                .map(|s| s.to_string())
                .unwrap_or_else(|| "end_turn".to_string());

            // 如果 parser 没有生成 Message 事件，从 content_blocks 构建
            if !all_events
                .iter()
                .any(|e| matches!(e, QueryEvent::Message { .. }))
            {
                let content_blocks = parser.content_blocks();
                if !content_blocks.is_empty() {
                    let message = Message::new(MessageRole::Assistant, content_blocks.clone());
                    all_events.push(QueryEvent::Message { message });
                }
            }

            // 确保 Started 事件存在
            let session_id = request.session_id.clone();
            if !all_events
                .iter()
                .any(|e| matches!(e, QueryEvent::Started { .. }))
            {
                all_events.insert(
                    0,
                    QueryEvent::Started {
                        session_id: session_id.clone(),
                    },
                );
            }

            // 确保 Finished 事件存在
            if !all_events
                .iter()
                .any(|e| matches!(e, QueryEvent::Finished { .. }))
            {
                all_events.push(QueryEvent::Finished { session_id });
            }

            (all_events, parsed_usage, Some(parsed_stop_reason))
        } else {
            // 非流式响应：保持原有逻辑
            let response_body = api_select_or_cancel(response.text(), &request)
                .await?
                .map_err(|e| ApiError::Http {
                    reason: t_with_params(
                        "api.readResponseBodyFailed",
                        &[("error", &e.to_string())],
                    ),
                })?;
            let assistant_content = extract_response_content(&response_body)?;

            let message = match &assistant_content {
                ProviderAssistantContent::Text(text) => Message::text(MessageRole::Assistant, text),
                ProviderAssistantContent::ToolUse {
                    id,
                    name,
                    input_json,
                } => Message::new(
                    MessageRole::Assistant,
                    vec![ContentBlock::ToolUse {
                        id: id.clone(),
                        name: name.clone(),
                        input_json: input_json.clone(),
                    }],
                ),
            };

            let estimator = token_estimator::TokenEstimator::default_estimator();
            let usage = Usage {
                input_tokens: estimator.estimate_messages(&request.messages),
                output_tokens: assistant_content.token_estimate(),
                ..Default::default()
            };

            let session_id = request.session_id.clone();
            let mut events = vec![QueryEvent::Started {
                session_id: session_id.clone(),
            }];
            if let ProviderAssistantContent::Text(text) = &assistant_content {
                events.push(QueryEvent::AssistantDelta { text: text.clone() });
            }
            events.push(QueryEvent::Message { message });
            events.push(QueryEvent::Finished { session_id });

            let stop_reason = match assistant_content {
                ProviderAssistantContent::Text(_) => "end_turn",
                ProviderAssistantContent::ToolUse { .. } => "tool_use",
            };

            (events, usage, Some(stop_reason.to_string()))
        };

        Ok(ModelStreamResponse {
            events: attach_retry_events(events, retry_events),
            usage,
            stop_reason,
        })
    }
}

fn attach_retry_events(
    mut events: Vec<QueryEvent>,
    retry_events: Vec<QueryEvent>,
) -> Vec<QueryEvent> {
    if retry_events.is_empty() {
        return events;
    }
    let insert_at = events
        .iter()
        .position(|event| !matches!(event, QueryEvent::Started { .. }))
        .unwrap_or(events.len());
    events.splice(insert_at..insert_at, retry_events);
    events
}

impl ModelProvider for HttpModelProvider {
    /// 返回 provider 名称。
    fn name(&self) -> &'static str {
        "http"
    }

    /// 发起真实 HTTP 模型请求。
    ///
    /// `request` 是模型请求；返回值包含 started、assistant_delta、message、finished 事件。
    /// 函数使用 reqwest 发送 JSON 请求，支持 SSE 流式响应和自动重试。
    /// 内部在独立线程创建 tokio runtime，以桥接同步 trait 与异步 HTTP 调用。
    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        let client = self.client.clone();
        let config = self.config.clone();
        let provider = HttpModelProvider { client, config };

        std::thread::spawn(move || {
            let rt = tokio::runtime::Runtime::new().map_err(|e| ApiError::ProviderUnavailable {
                reason: t_with_params("api.createTokioRuntimeFailed", &[("error", &e.to_string())]),
            })?;
            rt.block_on(provider.stream_message_async(request))
        })
        .join()
        .map_err(|_| ApiError::ProviderUnavailable {
            reason: t_with_params("api.httpRequestThreadPanic", &[]),
        })?
    }
}

/// mock provider。
///
/// 该 provider 用于 provider/request/stream/usage/error 的第一阶段真实可运行对照。
#[cfg(any(test, feature = "test-utils"))]
#[derive(Debug, Clone)]
pub struct MockModelProvider {
    /// provider 名称。
    provider_name: &'static str,
}

/// provider assistant 内容。
///
/// 该枚举表达 HTTP provider 从响应中解析出的普通文本或工具调用。
#[derive(Debug, Clone, PartialEq, Eq)]
enum ProviderAssistantContent {
    /// 普通文本。
    Text(String),
    /// 工具调用。
    ToolUse {
        /// 工具调用 ID。
        id: ToolUseId,
        /// 工具名称。
        name: String,
        /// 工具输入 JSON。
        input_json: String,
    },
}

impl ProviderAssistantContent {
    /// 估算输出 token 数。
    ///
    /// `self` 是 provider 响应内容；返回值用于 usage 粗略统计。
    /// 使用 TokenEstimator 提供比 `split_whitespace().count()` 更准确的估算。
    fn token_estimate(&self) -> u64 {
        let estimator = token_estimator::TokenEstimator::default_estimator();
        match self {
            ProviderAssistantContent::Text(text) => estimator.estimate_text(text),
            ProviderAssistantContent::ToolUse {
                name, input_json, ..
            } => estimator.estimate_text(name) + estimator.estimate_text(input_json),
        }
    }
}

/// 渲染模型请求 JSON（Anthropic Messages API 兼容格式）。
///
/// `request` 是模型请求；返回值是 Anthropic 兼容的 JSON 请求体。
/// 函数只构造内存 JSON，不访问网络。
fn render_request_body(request: &ModelRequest) -> String {
    // 构造 messages 数组
    let messages_json = request
        .messages
        .iter()
        .filter(|m| m.role != poem_protocol::MessageRole::System)
        .map(|message| {
            let role = message.role.as_str();
            let content = render_content_blocks(&message.content);
            format!(
                r#"{{"role":"{}","content":{}}}"#,
                escape_json(role),
                content
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    let messages_json = format!("[{messages_json}]");

    // 构造 system 字段
    let system_json = if !request.system_blocks.is_empty() {
        // 结构化 system 块（对齐 TS system 数组格式）
        let blocks: Vec<String> = request
            .system_blocks
            .iter()
            .map(|block| {
                let mut obj = serde_json::json!({
                    "type": "text",
                    "text": block.text,
                });
                if let Some(cache) = &block.cache_control {
                    obj["cache_control"] = cache.to_json();
                }
                obj.to_string()
            })
            .collect();
        format!(r#","system":[{}]"#, blocks.join(","))
    } else {
        match &request.system_prompt {
            Some(prompt) => format!(r#","system":"{}""#, escape_json(prompt)),
            None => {
                // 从消息中提取系统消息
                let system_texts: Vec<String> = request
                    .messages
                    .iter()
                    .filter(|m| m.role == poem_protocol::MessageRole::System)
                    .map(|m| m.text_content())
                    .filter(|t| !t.is_empty())
                    .collect();
                if system_texts.is_empty() {
                    String::new()
                } else {
                    format!(r#","system":"{}""#, escape_json(&system_texts.join("\n")))
                }
            }
        }
    };

    // 构造 tools 数组
    let tools_json = if request.tools.is_empty() {
        String::new()
    } else {
        let tool_defs: Vec<String> = request
            .tools
            .iter()
            .map(|tool| {
                let defer_loading = if tool.defer_loading {
                    r#","defer_loading":true"#
                } else {
                    ""
                };
                let cache_control = if let Some(cache) = &tool.cache_control {
                    format!(r#","cache_control":{}"#, cache.to_json())
                } else {
                    String::new()
                };
                format!(
                    r#"{{"name":"{}","description":"{}","input_schema":{}{defer_loading}{cache_control}}}"#,
                    escape_json(&tool.name),
                    escape_json(&tool.description),
                    tool.input_schema_json
                )
            })
            .collect();
        format!(r#","tools":[{}]"#, tool_defs.join(","))
    };

    // 构造 temperature 字段
    let temp_json = match request.temperature {
        Some(t) => format!(r#","temperature":{t}"#),
        None => String::new(),
    };
    let effort_json = render_effort_json(request);
    let output_config_json = render_output_config_json(request);
    let metadata_json = render_request_metadata_json(request);

    format!(
        r#"{{"model":"{}","max_tokens":{},"stream":{}{system_json}{tools_json}{temp_json}{effort_json}{output_config_json}{metadata_json},"messages":{messages_json}}}"#,
        escape_json(&request.model),
        request.max_tokens,
        request.stream,
    )
}

/// 渲染推理 effort 参数。
fn render_effort_json(request: &ModelRequest) -> String {
    match resolve_applied_effort(&request.model, request.effort.as_ref()) {
        Some(ModelEffort::Level(level)) => format!(r#","effort":"{}""#, escape_json(&level)),
        Some(ModelEffort::Numeric(value)) => format!(r#","effort":{value}"#),
        None => String::new(),
    }
}

/// 渲染结构化输出配置。
fn render_output_config_json(request: &ModelRequest) -> String {
    let Some(format_json) = request.output_format_json.as_deref() else {
        return String::new();
    };
    let Ok(format_value) = serde_json::from_str::<serde_json::Value>(format_json) else {
        return String::new();
    };
    let output_config = serde_json::json!({ "format": format_value });
    format!(r#","output_config":{}"#, output_config)
}

/// 渲染请求元数据。
fn render_request_metadata_json(request: &ModelRequest) -> String {
    if request.query_source.is_none()
        && !request.is_non_interactive_session
        && !request.has_append_system_prompt
        && request.mcp_tools.is_empty()
    {
        return String::new();
    }
    let metadata = serde_json::json!({
        "query_source": request.query_source,
        "is_non_interactive": request.is_non_interactive_session,
        "has_append_system_prompt": request.has_append_system_prompt,
        "mcp_tools": request.mcp_tools,
    });
    format!(r#","metadata":{}"#, metadata)
}

/// 渲染内容块为 JSON。
///
/// `blocks` 是消息内容块列表；返回值是 JSON 字符串。
/// 单个文本块返回字符串，多个块返回数组。
fn render_content_blocks(blocks: &[poem_protocol::ContentBlock]) -> String {
    if blocks.len() == 1
        && let poem_protocol::ContentBlock::Text { text } = &blocks[0]
    {
        return format!("\"{}\"", escape_json(text));
    }
    let items: Vec<String> = blocks
        .iter()
        .map(|block| match block {
            poem_protocol::ContentBlock::Text { text } => {
                format!(r#"{{"type":"text","text":"{}"}}"#, escape_json(text))
            }
            poem_protocol::ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => {
                format!(
                    r#"{{"type":"tool_use","id":"{}","name":"{}","input":{}}}"#,
                    escape_json(id.as_str()),
                    escape_json(name),
                    input_json
                )
            }
            poem_protocol::ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                format!(
                    r#"{{"type":"tool_result","tool_use_id":"{}","content":"{}","is_error":{}}}"#,
                    escape_json(tool_use_id.as_str()),
                    escape_json(content),
                    is_error
                )
            }
            poem_protocol::ContentBlock::ToolResultBlocks {
                tool_use_id,
                content,
                is_error,
            } => {
                format!(
                    r#"{{"type":"tool_result","tool_use_id":"{}","content":{},"is_error":{}}}"#,
                    escape_json(tool_use_id.as_str()),
                    render_tool_result_content_blocks(content),
                    is_error
                )
            }
            poem_protocol::ContentBlock::Image { media_type, data, .. } => {
                format!(
                    r#"{{"type":"image","source":{{"type":"base64","media_type":"{}","data":"{}"}}}}"#,
                    escape_json(media_type),
                    escape_json(data)
                )
            }
            poem_protocol::ContentBlock::Thinking { thinking , .. } => {
                format!(
                    r#"{{"type":"thinking","thinking":"{}"}}"#,
                    escape_json(thinking)
                )
            }
            poem_protocol::ContentBlock::Audio { media_type, data } => serde_json::json!({"type":"audio","source":{"type":"base64","media_type":media_type,"data":data}}).to_string(),
            poem_protocol::ContentBlock::Document { media_type, data } => {
                format!(
                    r#"{{"type":"document","source":{{"type":"base64","media_type":"{}","data":"{}"}}}}"#,
                    escape_json(media_type),
                    escape_json(data)
                )
            }
        })
        .collect();
    format!("[{}]", items.join(","))
}

/// 渲染结构化 tool_result.content 数组为 JSON。
///
/// `blocks` 是工具结果内部 content blocks；返回值用于 debug/request body 文本渲染。
fn render_tool_result_content_blocks(blocks: &[poem_protocol::ToolResultContentBlock]) -> String {
    let items = blocks
        .iter()
        .map(|block| match block {
            poem_protocol::ToolResultContentBlock::Text { text } => {
                format!(r#"{{"type":"text","text":"{}"}}"#, escape_json(text))
            }
            poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                format!(
                    r#"{{"type":"tool_reference","tool_name":"{}"}}"#,
                    escape_json(tool_name)
                )
            }
            poem_protocol::ToolResultContentBlock::Image { media_type, data } => {
                format!(
                    r#"{{"type":"image","source":{{"type":"base64","media_type":"{}","data":"{}"}}}}"#,
                    escape_json(media_type),
                    escape_json(data)
                )
            }
        })
        .collect::<Vec<_>>();
    format!("[{}]", items.join(","))
}

/// 提取响应文本。
///
/// `body` 是 JSON 响应体；返回值优先读取 `content` 字段，其次读取 `text` 字段。
/// 该函数用于兼容本地代理和测试端点，不执行完整 JSON schema 校验。
fn extract_response_text(body: &str) -> Result<String, ApiError> {
    extract_json_string_field(body, "content")
        .or_else(|| extract_json_string_field(body, "text"))
        .ok_or_else(|| ApiError::Parse {
            reason: t_with_params("api.responseMissingContentTextField", &[]),
        })
}

/// 提取 provider assistant 内容。
///
/// `body` 是 JSON 或 SSE 响应体；返回值优先解析 tool_use，其次解析 content/text。
/// tool_use 支持本地代理返回 `tool_use_id`、`name`、`input_json` 字段。
/// 该函数优先使用 serde_json 进行标准解析，失败时回退到简单字符串匹配。
fn extract_response_content(body: &str) -> Result<ProviderAssistantContent, ApiError> {
    if body
        .lines()
        .any(|line| line.trim_start().starts_with("data:"))
    {
        return extract_sse_response_content(body);
    }

    // 优先使用 serde_json 解析
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(body) {
        // 检查 tool_use
        if let Some(tool_use) = value.get("tool_use") {
            return parse_provider_tool_use(tool_use);
        }
        if let Some(content) = value.get("content")
            && let Some(content) = parse_provider_content_blocks(content)?
        {
            return Ok(content);
        }
        // 检查 content/text 字段
        if let Some(text) = value
            .get("content")
            .or_else(|| value.get("text"))
            .and_then(|v| v.as_str())
        {
            return Ok(ProviderAssistantContent::Text(text.to_string()));
        }
    }

    // 回退到简单字符串匹配
    if body.contains("\"tool_use\"") || body.contains("\"tool_use_id\"") {
        let id_text = extract_json_string_field(body, "tool_use_id")
            .or_else(|| extract_json_string_field(body, "id"))
            .ok_or_else(|| ApiError::Parse {
                reason: t_with_params("api.toolUseResponseMissingIdField", &[]),
            })?;
        let name = extract_json_string_field(body, "name").ok_or_else(|| ApiError::Parse {
            reason: t_with_params("api.toolUseResponseMissingNameField", &[]),
        })?;
        let input_json = extract_json_string_field(body, "input_json")
            .or_else(|| extract_json_object_field(body, "input"))
            .unwrap_or_else(|| "{}".to_string());
        let id = ToolUseId::new(id_text).map_err(|error| ApiError::Parse {
            reason: error.to_string(),
        })?;
        return Ok(ProviderAssistantContent::ToolUse {
            id,
            name,
            input_json,
        });
    }
    extract_response_text(body).map(ProviderAssistantContent::Text)
}

fn parse_provider_content_blocks(
    content: &serde_json::Value,
) -> Result<Option<ProviderAssistantContent>, ApiError> {
    let Some(blocks) = content.as_array() else {
        return Ok(None);
    };

    let mut text_parts = Vec::new();
    for block in blocks {
        match block.get("type").and_then(serde_json::Value::as_str) {
            Some("tool_use") => return parse_provider_tool_use(block).map(Some),
            Some("text") => {
                if let Some(text) = block.get("text").and_then(serde_json::Value::as_str) {
                    text_parts.push(text.to_string());
                }
            }
            _ => {}
        }
    }

    if text_parts.is_empty() {
        Ok(None)
    } else {
        Ok(Some(ProviderAssistantContent::Text(text_parts.join(""))))
    }
}

fn parse_provider_tool_use(
    tool_use: &serde_json::Value,
) -> Result<ProviderAssistantContent, ApiError> {
    let id_text = tool_use
        .get("id")
        .or_else(|| tool_use.get("tool_use_id"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::Parse {
            reason: t_with_params("api.toolUseResponseMissingIdField", &[]),
        })?;
    let name = tool_use
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ApiError::Parse {
            reason: t_with_params("api.toolUseResponseMissingNameField", &[]),
        })?;
    let input_json = tool_use
        .get("input")
        .map(|v| v.to_string())
        .or_else(|| {
            tool_use
                .get("input_json")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "{}".to_string());
    let id = ToolUseId::new(id_text.to_string()).map_err(|error| ApiError::Parse {
        reason: error.to_string(),
    })?;
    Ok(ProviderAssistantContent::ToolUse {
        id,
        name: name.to_string(),
        input_json,
    })
}

/// 提取 SSE 响应内容。
///
/// `body` 是 text/event-stream 文本；返回值会按 `data:` 帧顺序合并 content/text delta。
/// 如果任一帧包含 tool_use，则优先返回该工具调用，供 core 执行真实工具循环。
fn extract_sse_response_content(body: &str) -> Result<ProviderAssistantContent, ApiError> {
    let mut text_parts = Vec::new();
    for payload in parse_sse_data_frames(body) {
        if payload == "[DONE]" {
            continue;
        }
        if payload.contains("\"tool_use\"") || payload.contains("\"tool_use_id\"") {
            return extract_response_content(&payload);
        }
        if let Some(text) = extract_json_string_field(&payload, "delta")
            .or_else(|| extract_json_string_field(&payload, "content"))
            .or_else(|| extract_json_string_field(&payload, "text"))
        {
            text_parts.push(text);
        }
    }
    if text_parts.is_empty() {
        return Err(ApiError::Parse {
            reason: t_with_params("api.sseResponseMissingDataContentTextField", &[]),
        });
    }
    Ok(ProviderAssistantContent::Text(text_parts.join("")))
}

/// 解析 SSE data 帧。
///
/// `source` 是完整 SSE 响应体；返回值是按事件顺序合并后的 data payload。
/// 该函数支持同一事件内多行 `data:`，并忽略 event/id/retry 注释行。
fn parse_sse_data_frames(source: &str) -> Vec<String> {
    let mut frames = Vec::new();
    let mut current = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed.is_empty() {
            if !current.is_empty() {
                frames.push(current.join("\n"));
                current.clear();
            }
            continue;
        }
        if let Some(payload) = trimmed.trim_start().strip_prefix("data:") {
            current.push(payload.trim_start().to_string());
        }
    }
    if !current.is_empty() {
        frames.push(current.join("\n"));
    }
    frames
}

/// 使用 serde_json 从 JSON 文本中提取字符串字段。
///
/// `source` 是 JSON 文本；`field` 是字段名。
/// 返回值是字段的字符串值；缺失、类型不匹配或解析失败时返回 `None`。
/// 该函数使用 serde_json 进行标准 JSON 解析，支持转义字符和嵌套结构。
pub fn extract_json_string(source: &str, field: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(source).ok()?;
    match value.get(field)? {
        serde_json::Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// 提取 JSON 字符串字段（简单字符串匹配版本）。
///
/// `source` 是 JSON 文本；`field` 是字段名。
/// 返回值是未反转义的简单字符串字段，适用于 provider 本地代理响应。
/// 对于需要正确处理转义字符的场景，应使用 `extract_json_string`。
fn extract_json_string_field(source: &str, field: &str) -> Option<String> {
    let key = format!("\"{field}\"");
    let start = source.find(&key)?;
    let after_key = &source[start + key.len()..];
    let colon = after_key.find(':')?;
    let after_colon = after_key[colon + 1..].trim_start();
    let value = after_colon.strip_prefix('"')?;
    let end = value.find('"')?;
    Some(value[..end].to_string())
}

/// 提取 JSON 对象字段的原始文本。
///
/// `source` 是 JSON 文本；`field` 是字段名。
/// 返回值包含对象花括号，适合把工具 input 原样传给工具 schema 层。
fn extract_json_object_field(source: &str, field: &str) -> Option<String> {
    let key = format!("\"{field}\"");
    let start = source.find(&key)?;
    let after_key = &source[start + key.len()..];
    let colon = after_key.find(':')?;
    let after_colon = after_key[colon + 1..].trim_start();
    let mut depth = 0_i32;
    let mut end_index = None;
    for (index, ch) in after_colon.char_indices() {
        if ch == '{' {
            depth += 1;
        }
        if ch == '}' {
            depth -= 1;
            if depth == 0 {
                end_index = Some(index + ch.len_utf8());
                break;
            }
        }
        if index == 0 && ch != '{' {
            return None;
        }
    }
    end_index.map(|end| after_colon[..end].to_string())
}

/// 转义 JSON 字符串。
///
/// `value` 是原始文本；返回值可放入 JSON 字符串值。
fn escape_json(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

#[cfg(any(test, feature = "test-utils"))]
impl MockModelProvider {
    /// 创建 mock provider。
    ///
    /// 返回值不读取配置、不访问网络、不需要 API key。
    /// 该函数不会失败。
    pub fn new() -> Self {
        Self {
            provider_name: "mock",
        }
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl Default for MockModelProvider {
    /// 创建默认 mock provider。
    ///
    /// 返回值等价于 `MockModelProvider::new()`。
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl ModelProvider for MockModelProvider {
    /// 返回 mock provider 名称。
    ///
    /// 返回值固定为 `mock`，用于 golden 对照。
    fn name(&self) -> &'static str {
        self.provider_name
    }

    /// 执行 mock 流式请求。
    ///
    /// `request` 是已经构造成功的模型请求；返回值包含 started、assistant_delta、message、finished。
    /// 该函数不连接真实模型，不读取密钥，也不写日志。
    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        let session_id = request.session_id;
        let text = format!("PoemAI mock api response via {}", request.model);
        let message = Message::text(MessageRole::Assistant, text.clone());
        let estimator = token_estimator::TokenEstimator::default_estimator();
        let usage = Usage {
            input_tokens: estimator.estimate_messages(&request.messages),
            output_tokens: estimator.estimate_text(&text),
            ..Default::default()
        };
        Ok(ModelStreamResponse {
            events: vec![
                QueryEvent::Started {
                    session_id: session_id.clone(),
                },
                QueryEvent::AssistantDelta { text },
                QueryEvent::Message { message },
                QueryEvent::Finished { session_id },
            ],
            usage,
            stop_reason: Some("end_turn".to_string()),
        })
    }
}

/// 可配置的 mock provider。
///
/// 该 provider 支持预设响应序列，用于测试工具调用循环、多轮对话等场景。
/// 每次调用 `stream_message` 会按顺序返回预设响应，直到耗尽后返回默认文本响应。
#[cfg(any(test, feature = "test-utils"))]
#[derive(Debug, Clone)]
pub struct ConfigurableMockProvider {
    /// provider 名称。
    provider_name: &'static str,
    /// 预设响应序列。
    responses: Vec<MockResponse>,
    /// 当前响应索引。
    index: std::cell::Cell<usize>,
}

/// 预设响应。
#[cfg(any(test, feature = "test-utils"))]
#[derive(Debug, Clone)]
pub struct MockResponse {
    /// 响应事件。
    pub events: Vec<QueryEvent>,
    /// usage 信息。
    pub usage: Usage,
    /// 停止原因。
    pub stop_reason: Option<String>,
}

#[cfg(any(test, feature = "test-utils"))]
impl MockResponse {
    /// 创建文本响应。
    pub fn text(text: impl Into<String>) -> Self {
        let text = text.into();
        let message = Message::text(MessageRole::Assistant, text.clone());
        Self {
            events: vec![
                QueryEvent::AssistantDelta { text },
                QueryEvent::Message { message },
            ],
            usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                ..Default::default()
            },
            stop_reason: Some("end_turn".to_string()),
        }
    }

    /// 创建工具调用响应。
    pub fn tool_use(
        tool_id: impl Into<String>,
        tool_name: impl Into<String>,
        input_json: impl Into<String>,
    ) -> Self {
        let id = ToolUseId::new(tool_id.into()).unwrap();
        let name = tool_name.into();
        let input = input_json.into();
        let message = Message::new(
            MessageRole::Assistant,
            vec![ContentBlock::ToolUse {
                id,
                name,
                input_json: input,
            }],
        );
        Self {
            events: vec![QueryEvent::Message { message }],
            usage: Usage {
                input_tokens: 10,
                output_tokens: 5,
                ..Default::default()
            },
            stop_reason: Some("tool_use".to_string()),
        }
    }

    /// 创建错误响应。
    pub fn error(error_type: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            events: vec![QueryEvent::Error {
                error_type: error_type.into(),
                message: message.into(),
            }],
            usage: Usage::default(),
            stop_reason: None,
        }
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl ConfigurableMockProvider {
    /// 创建可配置 mock provider。
    pub fn new(responses: Vec<MockResponse>) -> Self {
        Self {
            provider_name: "configurable-mock",
            responses,
            index: std::cell::Cell::new(0),
        }
    }

    /// 创建带工具调用的 mock provider。
    ///
    /// 第一次返回 tool_use，第二次返回文本响应。
    pub fn with_tool_call(
        tool_id: &str,
        tool_name: &str,
        input_json: &str,
        final_text: &str,
    ) -> Self {
        Self::new(vec![
            MockResponse::tool_use(tool_id, tool_name, input_json),
            MockResponse::text(final_text),
        ])
    }
}

#[cfg(any(test, feature = "test-utils"))]
impl ModelProvider for ConfigurableMockProvider {
    fn name(&self) -> &'static str {
        self.provider_name
    }

    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        let session_id = request.session_id;
        let current_index = self.index.get();

        if current_index < self.responses.len() {
            let response = &self.responses[current_index];
            self.index.set(current_index + 1);
            let mut events = vec![QueryEvent::Started {
                session_id: session_id.clone(),
            }];
            events.extend(response.events.clone());
            events.push(QueryEvent::Usage {
                input_tokens: response.usage.input_tokens,
                output_tokens: response.usage.output_tokens,
            });
            events.push(QueryEvent::Finished {
                session_id: session_id.clone(),
            });
            Ok(ModelStreamResponse {
                events,
                usage: response.usage.clone(),
                stop_reason: response.stop_reason.clone(),
            })
        } else {
            // 耗尽预设后返回默认文本响应
            let text = format!("mock exhausted response via {}", request.model);
            let message = Message::text(MessageRole::Assistant, text.clone());
            Ok(ModelStreamResponse {
                events: vec![
                    QueryEvent::Started {
                        session_id: session_id.clone(),
                    },
                    QueryEvent::AssistantDelta { text },
                    QueryEvent::Message { message },
                    QueryEvent::Usage {
                        input_tokens: 10,
                        output_tokens: 5,
                    },
                    QueryEvent::Finished { session_id },
                ],
                usage: Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                    ..Default::default()
                },
                stop_reason: Some("end_turn".to_string()),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ApiCancellationToken, Bytes, ConfigurableMockProvider, HttpModelProvider,
        HttpProviderConfig, MockModelProvider, ModelEffort, ModelProvider, ModelRequest,
        RequestTraceContext, ToolDefinition, extract_response_content, extract_response_text,
        parse_sse_data_frames, parse_sse_stream, parse_sse_stream_with_cancel, render_request_body,
        resolve_applied_effort_with_env,
    };
    use poem_protocol::{ContentBlock, Message, MessageRole, QueryEvent, SessionId, ToolUseId};
    use std::time::Duration;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// 校验模型请求成功构造。
    #[test]
    fn api_cancellation_token_records_timeout_reason_before_cancelling() {
        let user = ApiCancellationToken::new();
        user.cancel();
        assert!(user.is_cancelled() && !user.is_timed_out());

        let timed = ApiCancellationToken::new();
        let observer = timed.clone();
        assert!(!observer.is_cancelled() && !observer.is_timed_out());
        timed.cancel_timed_out();
        assert!(observer.is_cancelled() && observer.is_timed_out());
    }

    #[test]
    fn model_request_accepts_valid_input() {
        let request = ModelRequest::new(
            SessionId::new("session-api").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        assert_eq!(request.model, "mock-model");
    }

    #[test]
    fn request_trace_context_rejects_invalid_or_zero_ids() {
        assert!(RequestTraceContext::new("invalid", "").is_err());
        assert!(
            RequestTraceContext::new(
                "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
                ""
            )
            .is_err()
        );
        assert!(
            RequestTraceContext::new(
                "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
                ""
            )
            .is_err()
        );
    }

    #[test]
    fn request_trace_context_accepts_valid_w3c_headers() {
        let context = RequestTraceContext::new(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "vendor=value",
        )
        .unwrap();
        assert_eq!(
            context.traceparent(),
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
        );
        assert_eq!(context.tracestate(), Some("vendor=value"));
    }

    /// 校验模型请求可以携带取消令牌。
    #[test]
    fn model_request_observes_cancellation_token() {
        let token = ApiCancellationToken::new();
        let request = ModelRequest::new(
            SessionId::new("session-api-cancel").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_cancellation_token(token.clone());
        assert!(!request.is_cancelled());
        token.cancel();
        assert!(request.is_cancelled());
    }

    #[test]
    fn request_body_includes_effort_like_ts_applied_effort() {
        let level = ModelRequest::new(
            SessionId::new("session-api-effort-level").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_effort(ModelEffort::Level("high".to_string()));
        let numeric = ModelRequest::new(
            SessionId::new("session-api-effort-numeric").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_effort(ModelEffort::Numeric(85));

        let level_body: serde_json::Value =
            serde_json::from_str(&render_request_body(&level)).unwrap();
        let numeric_body: serde_json::Value =
            serde_json::from_str(&render_request_body(&numeric)).unwrap();

        assert_eq!(level_body["effort"], "high");
        assert_eq!(numeric_body["effort"], 85);
    }

    #[test]
    fn resolve_applied_effort_matches_ts_env_override_and_max_clamp() {
        let request_effort = ModelEffort::Level("low".to_string());

        assert_eq!(
            resolve_applied_effort_with_env(
                "claude-sonnet-4-20250514",
                Some(&request_effort),
                Some("HIGH".to_string()),
            ),
            Some(ModelEffort::Level("high".to_string()))
        );
        assert_eq!(
            resolve_applied_effort_with_env(
                "claude-sonnet-4-20250514",
                Some(&request_effort),
                Some("85abc".to_string()),
            ),
            Some(ModelEffort::Numeric(85))
        );
        assert_eq!(
            resolve_applied_effort_with_env(
                "claude-sonnet-4-20250514",
                Some(&request_effort),
                Some("unset".to_string()),
            ),
            None
        );
        assert_eq!(
            resolve_applied_effort_with_env(
                "claude-sonnet-4-20250514",
                Some(&request_effort),
                Some("auto".to_string()),
            ),
            None
        );
        assert_eq!(
            resolve_applied_effort_with_env(
                "claude-sonnet-4-20250514",
                Some(&ModelEffort::Level("max".to_string())),
                None,
            ),
            Some(ModelEffort::Level("high".to_string()))
        );
        assert_eq!(
            resolve_applied_effort_with_env(
                "claude-opus-4-6-20260101",
                Some(&ModelEffort::Level("max".to_string())),
                None,
            ),
            Some(ModelEffort::Level("max".to_string()))
        );
    }

    /// 校验空模型名会失败。
    #[test]
    fn model_request_rejects_empty_model() {
        assert!(
            ModelRequest::new(
                SessionId::new("session-api").unwrap(),
                " ",
                vec![Message::text(MessageRole::User, "hello")]
            )
            .is_err()
        );
    }

    /// 校验 mock provider 产生稳定事件。
    #[test]
    fn mock_provider_streams_events() {
        let provider = MockModelProvider::new();
        let request = ModelRequest::new(
            SessionId::new("session-api").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        let response = provider.stream_message(request).unwrap();
        assert_eq!(response.events.len(), 4);
        assert!(response.usage.total_tokens() > 0);
    }

    /// 校验 HTTP provider 配置会脱敏。
    #[test]
    fn http_config_redacts_secret() {
        let config = HttpProviderConfig::new(
            "local",
            "http://127.0.0.1:8080/v1/messages",
            "secret-key",
            Duration::from_secs(1),
        )
        .unwrap();
        let summary = config.render_redacted();
        assert!(summary.contains("<redacted>"));
        assert!(!summary.contains("secret-key"));
        let debug = format!("{config:?}");
        assert!(debug.contains("<redacted>"), "{debug}");
        assert!(!debug.contains("secret-key"), "{debug}");
    }

    /// 校验 HTTPS 配置也被接受。
    #[test]
    fn http_config_accepts_https() {
        let config = HttpProviderConfig::new(
            "openai",
            "https://api.openai.com",
            "sk-test",
            Duration::from_secs(30),
        );
        assert!(config.is_ok());
    }

    /// 校验非 http/https scheme 被拒绝。
    #[test]
    fn http_config_rejects_ftp_scheme() {
        let config =
            HttpProviderConfig::new("bad", "ftp://example.com", "key", Duration::from_secs(1));
        assert!(config.is_err());
    }

    /// 校验响应文本提取。
    #[test]
    fn response_text_is_extracted() {
        assert_eq!(
            extract_response_text(r#"{"content":"hello"}"#).unwrap(),
            "hello"
        );
    }

    /// 校验 provider 响应中的工具调用可以解析为协议内容。
    #[test]
    fn response_tool_use_is_extracted() {
        let content = extract_response_content(
            r#"{"tool_use":{"id":"tool-http","name":"Echo","input":{"value":"ok"}}}"#,
        )
        .unwrap();
        assert!(matches!(
            content,
            super::ProviderAssistantContent::ToolUse {
                name,
                input_json,
                ..
            } if name == "Echo" && input_json == r#"{"value":"ok"}"#
        ));
    }

    #[test]
    fn response_content_array_tool_use_is_extracted_like_anthropic_message() {
        let content = extract_response_content(
            r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"checking"},{"type":"tool_use","id":"tool-content","name":"Read","input":{"file_path":"src/main.rs"}}],"stop_reason":"tool_use"}"#,
        )
        .unwrap();
        assert!(matches!(
            content,
            super::ProviderAssistantContent::ToolUse {
                name,
                input_json,
                ..
            } if name == "Read" && input_json == r#"{"file_path":"src/main.rs"}"#
        ));
    }

    #[test]
    fn response_content_array_text_is_joined_like_ts_adapter_output() {
        let content = extract_response_content(
            r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"hello "},{"type":"text","text":"world"}],"stop_reason":"end_turn"}"#,
        )
        .unwrap();
        assert_eq!(
            content,
            super::ProviderAssistantContent::Text("hello world".to_string())
        );
    }

    /// 校验 SSE data 帧可以解析并合并为文本响应。
    #[test]
    fn sse_text_response_is_extracted() {
        let body = "event: message\r\ndata: {\"delta\":\"你\"}\r\n\r\ndata: {\"delta\":\"好\"}\r\n\r\ndata: [DONE]\r\n\r\n";
        assert_eq!(
            parse_sse_data_frames(body),
            vec![
                "{\"delta\":\"你\"}".to_string(),
                "{\"delta\":\"好\"}".to_string(),
                "[DONE]".to_string()
            ]
        );
        assert_eq!(
            extract_response_content(body).unwrap(),
            super::ProviderAssistantContent::Text("你好".to_string())
        );
    }

    /// 校验 SSE 中的工具调用可以进入协议内容。
    #[test]
    fn sse_tool_use_response_is_extracted() {
        let body = "data: {\"tool_use\":{\"id\":\"tool-sse\",\"name\":\"Echo\",\"input\":{\"value\":\"ok\"}}}\n\n";
        let content = extract_response_content(body).unwrap();
        assert!(matches!(
            content,
            super::ProviderAssistantContent::ToolUse {
                name,
                input_json,
                ..
            } if name == "Echo" && input_json == r#"{"value":"ok"}"#
        ));
    }

    /// 校验模型请求体会保留工具结果上下文。
    #[test]
    fn request_body_includes_tool_result_context() {
        let request = ModelRequest::new(
            SessionId::new("session-tool-result-body").unwrap(),
            "model-http",
            vec![
                Message::text(MessageRole::Assistant, "需要工具"),
                Message::new(
                    MessageRole::User,
                    vec![ContentBlock::ToolResult {
                        tool_use_id: ToolUseId::new("tool-body").unwrap(),
                        content: "文件内容".to_string(),
                        is_error: false,
                    }],
                ),
            ],
        )
        .unwrap();
        let body = render_request_body(&request);
        assert!(body.contains("需要工具"));
        assert!(body.contains("tool_result"));
        assert!(body.contains("tool-body"));
        assert!(body.contains("文件内容"));
    }

    /// 校验模型请求体会把结构化工具引用渲染为 tool_result content block 数组。
    #[test]
    fn request_body_includes_tool_reference_result_blocks() {
        let request = ModelRequest::new(
            SessionId::new("session-tool-reference-body").unwrap(),
            "model-http",
            vec![Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResultBlocks {
                    tool_use_id: ToolUseId::new("tool-search-body").unwrap(),
                    content: vec![poem_protocol::ToolResultContentBlock::ToolReference {
                        tool_name: "Read".to_string(),
                    }],
                    is_error: false,
                }],
            )],
        )
        .unwrap();
        let body = render_request_body(&request);
        assert!(body.contains(r#""type":"tool_result""#));
        assert!(body.contains(r#""tool_use_id":"tool-search-body""#));
        assert!(body.contains(r#""content":[{"type":"tool_reference","tool_name":"Read"}]"#));
        assert!(body.contains(r#""is_error":false"#));
    }

    #[test]
    fn request_body_omits_defer_loading_for_eager_tools() {
        let request = ModelRequest::new(
            SessionId::new("session-eager-tool-body").unwrap(),
            "model-http",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_tools(vec![ToolDefinition::new(
            "Read",
            "Read files",
            r#"{"type":"object","properties":{}}"#,
        )]);

        let body = render_request_body(&request);
        assert!(body.contains(r#""name":"Read""#));
        assert!(body.contains(r#""input_schema":{"type":"object","properties":{}}"#));
        assert!(!body.contains("defer_loading"));
    }

    #[test]
    fn request_body_includes_defer_loading_for_deferred_tools() {
        let request = ModelRequest::new(
            SessionId::new("session-deferred-tool-body").unwrap(),
            "model-http",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_tools(vec![
            ToolDefinition::new("Read", "Read files", r#"{"type":"object"}"#),
            ToolDefinition::new("WebFetch", "Fetch URLs", r#"{"type":"object"}"#)
                .with_defer_loading(true),
        ]);

        let body = render_request_body(&request);
        assert!(body.contains(
            r#""name":"WebFetch","description":"Fetch URLs","input_schema":{"type":"object"},"defer_loading":true"#
        ));
        assert!(body.contains(
            r#""name":"Read","description":"Read files","input_schema":{"type":"object"}"#
        ));
    }

    #[test]
    fn request_body_includes_output_config_and_query_metadata_like_ts_query_haiku() {
        let request = ModelRequest::new(
            SessionId::new("session-rename-query-haiku-body").unwrap(),
            "model-http",
            vec![Message::text(MessageRole::User, "conversation text")],
        )
        .unwrap()
        .with_output_format_json(
            r#"{"type":"json_schema","schema":{"type":"object","properties":{"name":{"type":"string"}},"required":["name"],"additionalProperties":false}}"#,
        )
        .with_query_source("rename_generate_name")
        .with_non_interactive_session(false)
        .with_append_system_prompt(false)
        .with_mcp_tools(Vec::new())
        .with_stream(false);

        let body = render_request_body(&request);
        let value: serde_json::Value = serde_json::from_str(&body).unwrap();

        assert_eq!(value["stream"], false);
        assert_eq!(value["output_config"]["format"]["type"], "json_schema");
        assert_eq!(
            value["output_config"]["format"]["schema"]["properties"]["name"]["type"],
            "string"
        );
        assert_eq!(value["metadata"]["query_source"], "rename_generate_name");
        assert_eq!(value["metadata"]["is_non_interactive"], false);
        assert_eq!(value["metadata"]["has_append_system_prompt"], false);
        assert_eq!(value["metadata"]["mcp_tools"], serde_json::json!([]));
    }

    /// 校验 HTTP provider 使用 reqwest 发起 POST 请求。
    #[tokio::test]
    async fn http_provider_posts_to_mock_server() {
        let mock_server = MockServer::start().await;
        let response_body = r#"{"content":"mock server response"}"#;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .and(header("authorization", "Bearer test-key"))
            .and(header("content-type", "application/json"))
            .and(header(
                "traceparent",
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            ))
            .and(header("tracestate", "vendor=value"))
            .respond_with(ResponseTemplate::new(200).set_body_string(response_body))
            .expect(1)
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::new(
            "mock",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-reqwest").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_trace_context(
            RequestTraceContext::new(
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
                "vendor=value",
            )
            .unwrap(),
        );
        let response = provider.stream_message(request).unwrap();
        assert!(
            response
                .events
                .iter()
                .any(|event| format!("{event:?}").contains("mock server response"))
        );
    }

    /// 校验 HTTP provider 接受旧版 TS 允许的完整 `/v1/messages` endpoint。
    #[tokio::test]
    async fn http_provider_accepts_complete_messages_endpoint_like_ts() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"content":"ok"}"#))
            .expect(1)
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::new(
            "mock",
            format!("{}/v1/messages", mock_server.uri()),
            "test-key",
            Duration::from_secs(5),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-complete-endpoint").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();

        let response = provider.stream_message(request).unwrap();

        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message } if message.text_content() == "ok"
        )));
    }

    /// 校验旧 HTTP provider 在 OpenAI 协议下使用 chat completions，而不是 Anthropic messages。
    #[tokio::test]
    async fn http_provider_uses_openai_chat_completions_when_provider_is_openai() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .and(header("authorization", "Bearer test-key"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"id":"chatcmpl_1","model":"gpt-test","choices":[{"message":{"content":"openai ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#,
            ))
            .expect(1)
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::with_retry(
            "openai",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
            0,
            Duration::from_millis(1),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-openai-http-provider").unwrap(),
            "gpt-test",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_stream(false);

        let response = provider.stream_message(request).unwrap();

        assert_eq!(response.stop_reason, Some("stop".to_string()));
        assert_eq!(response.usage.input_tokens, 3);
        assert_eq!(response.usage.output_tokens, 2);
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.role == MessageRole::Assistant && message.text_content() == "openai ok"
        )));
    }

    /// 校验 HTTP provider 处理 tool_use JSON 响应。
    #[tokio::test]
    async fn http_provider_handles_tool_use_response() {
        let mock_server = MockServer::start().await;
        let response_body =
            r#"{"tool_use":{"id":"tool-123","name":"Read","input":{"path":"/tmp/test"}}}"#;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(response_body))
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::new(
            "mock",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-tool").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "read file")],
        )
        .unwrap();
        let response = provider.stream_message(request).unwrap();
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.content.iter().any(|block| matches!(
                    block,
                    ContentBlock::ToolUse { name, .. } if name == "Read"
                ))
        )));
        assert_eq!(response.stop_reason, Some("tool_use".to_string()));
    }

    #[tokio::test]
    async fn http_provider_handles_anthropic_content_array_tool_use_response() {
        let mock_server = MockServer::start().await;
        let response_body = r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"tool_use","id":"tool-456","name":"Write","input":{"file_path":"notes.md","content":"ok"}}],"stop_reason":"tool_use"}"#;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(response_body))
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::new(
            "mock",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-content-tool").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "write file")],
        )
        .unwrap();
        let response = provider.stream_message(request).unwrap();
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.content.iter().any(|block| matches!(
                    block,
                    ContentBlock::ToolUse { name, input_json, .. }
                        if name == "Write" && input_json.contains("notes.md")
                ))
        )));
        assert_eq!(response.stop_reason, Some("tool_use".to_string()));
    }

    /// 校验 HTTP provider 处理 SSE 流式响应。
    #[tokio::test]
    async fn http_provider_handles_sse_stream() {
        let mock_server = MockServer::start().await;
        let sse_body =
            "data: {\"delta\":\"你好\"}\n\ndata: {\"delta\":\"世界\"}\n\ndata: [DONE]\n\n";
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse_body),
            )
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::new(
            "mock",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-sse").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        let response = provider.stream_message(request).unwrap();
        assert!(
            response
                .events
                .iter()
                .any(|event| format!("{event:?}").contains("你好世界"))
        );
    }

    /// 校验 HTTP 429 自动重试。
    #[tokio::test]
    async fn http_provider_retries_on_429() {
        let mock_server = MockServer::start().await;
        // 第一次返回 429，第二次返回 200
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
            .up_to_n_times(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"content":"ok"}"#))
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::new(
            "mock",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-429").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        let response = provider.stream_message(request).unwrap();
        assert!(
            response
                .events
                .iter()
                .any(|event| format!("{event:?}").contains("ok"))
        );
    }

    /// 校验 HTTP 5xx 自动重试。
    #[tokio::test]
    async fn http_provider_retries_on_500() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .mount(&mock_server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"content":"recovered"}"#))
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::new(
            "mock",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-500").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        let response = provider.stream_message(request).unwrap();
        assert!(
            response
                .events
                .iter()
                .any(|event| format!("{event:?}").contains("recovered"))
        );
    }

    /// 校验 HTTP 429 耗尽重试后返回 RateLimit 错误。
    #[tokio::test]
    async fn http_provider_fails_after_429_exhausted() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::with_retry(
            "mock",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
            2,
            Duration::from_millis(1),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-429-fail").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        let result = provider.stream_message(request);
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            super::ApiError::RateLimit { .. }
        ));
    }

    /// 校验 HTTP 400 prompt_too_long 错误检测。
    #[tokio::test]
    async fn http_provider_detects_prompt_too_long() {
        let mock_server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(400).set_body_string(
                r#"{"error":{"type":"invalid_request_error","message":"prompt is too long"}}"#,
            ))
            .mount(&mock_server)
            .await;

        let config = HttpProviderConfig::new(
            "mock",
            mock_server.uri(),
            "test-key",
            Duration::from_secs(5),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("session-prompt-long").unwrap(),
            "test-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        let result = provider.stream_message(request);
        assert!(result.is_err());
        assert!(matches!(
            result.unwrap_err(),
            super::ApiError::PromptTooLong { .. }
        ));
    }

    /// 校验 parse_sse_stream 流式解析。
    #[tokio::test]
    async fn parse_sse_stream_basic() {
        let data =
            b"data: {\"delta\":\"hello\"}\n\ndata: {\"delta\":\" world\"}\n\ndata: [DONE]\n\n";
        let stream = Box::pin(futures::stream::once(async {
            Ok::<_, reqwest::Error>(Bytes::from_static(data))
        }));
        let events = parse_sse_stream(stream).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].data, "{\"delta\":\"hello\"}");
        assert_eq!(events[1].data, "{\"delta\":\" world\"}");
    }

    /// 校验 parse_sse_stream 支持 multi-line data。
    #[tokio::test]
    async fn parse_sse_stream_multi_line_data() {
        let data = b"data: line1\ndata: line2\n\ndata: [DONE]\n\n";
        let stream = Box::pin(futures::stream::once(async {
            Ok::<_, reqwest::Error>(Bytes::from_static(data))
        }));
        let events = parse_sse_stream(stream).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "line1\nline2");
    }

    /// 校验 parse_sse_stream 支持 event 类型。
    #[tokio::test]
    async fn parse_sse_stream_with_event_type() {
        let data = b"event: message_start\ndata: {\"type\":\"start\"}\n\nevent: message_stop\ndata: {\"type\":\"stop\"}\n\ndata: [DONE]\n\n";
        let stream = Box::pin(futures::stream::once(async {
            Ok::<_, reqwest::Error>(Bytes::from_static(data))
        }));
        let events = parse_sse_stream(stream).await.unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].event, Some("message_start".to_string()));
        assert_eq!(events[1].event, Some("message_stop".to_string()));
    }

    /// 校验 parse_sse_stream 跳过 [DONE] 终止符。
    #[tokio::test]
    async fn parse_sse_stream_skips_done() {
        let data = b"data: {\"text\":\"ok\"}\n\ndata: [DONE]\n\n";
        let stream = Box::pin(futures::stream::once(async {
            Ok::<_, reqwest::Error>(Bytes::from_static(data))
        }));
        let events = parse_sse_stream(stream).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "{\"text\":\"ok\"}");
    }

    /// 校验 parse_sse_stream 处理分块传输。
    #[tokio::test]
    async fn parse_sse_stream_chunked() {
        let chunk1: &[u8] = b"data: {\"del";
        let chunk2: &[u8] = b"ta\":\"hello\"}\n\ndata: [DONE]\n\n";
        let stream = Box::pin(futures::stream::iter(vec![
            Ok::<_, reqwest::Error>(Bytes::from(chunk1)),
            Ok::<_, reqwest::Error>(Bytes::from(chunk2)),
        ]));
        let events = parse_sse_stream(stream).await.unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].data, "{\"delta\":\"hello\"}");
    }

    /// 校验可取消 SSE 解析器会在请求取消时停止。
    #[tokio::test]
    async fn parse_sse_stream_with_cancel_stops_when_cancelled() {
        let token = ApiCancellationToken::cancelled();
        let request = ModelRequest::new(
            SessionId::new("session-sse-cancel").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_cancellation_token(token);
        let stream = Box::pin(futures::stream::pending::<Result<Bytes, reqwest::Error>>());
        let result = parse_sse_stream_with_cancel(stream, &request).await;
        assert!(matches!(result, Err(super::ApiError::Cancelled)));
    }

    /// 校验 ConfigurableMockProvider 返回工具调用事件。
    #[test]
    fn configurable_mock_provider_returns_tool_use() {
        let provider = ConfigurableMockProvider::with_tool_call(
            "tool-test",
            "Read",
            r#"{"file_path":"/tmp/test"}"#,
            "done",
        );
        let request = ModelRequest::new(
            SessionId::new("session-configurable").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "read file")],
        )
        .unwrap();
        let response = provider.stream_message(request).unwrap();
        assert_eq!(response.stop_reason, Some("tool_use".to_string()));
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.content.iter().any(|block| matches!(
                    block,
                    ContentBlock::ToolUse { name, .. } if name == "Read"
                ))
        )));
    }

    /// 校验 ConfigurableMockProvider 多轮调用。
    #[test]
    fn configurable_mock_provider_multi_turn() {
        let provider =
            ConfigurableMockProvider::with_tool_call("tool-multi", "Echo", "{}", "final answer");
        let request = ModelRequest::new(
            SessionId::new("session-multi").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "use tool")],
        )
        .unwrap();
        // 第一次：工具调用
        let response1 = provider.stream_message(request.clone()).unwrap();
        assert_eq!(response1.stop_reason, Some("tool_use".to_string()));
        // 第二次：文本响应
        let response2 = provider.stream_message(request).unwrap();
        assert_eq!(response2.stop_reason, Some("end_turn".to_string()));
    }

    /// 校验 RateLimit 错误变体。
    #[test]
    fn rate_limit_error_is_retryable() {
        let err = super::ApiError::RateLimit {
            reason: "too many requests".to_string(),
            retry_after_seconds: Some(30),
        };
        assert!(err.is_retryable());
        assert!(!err.is_prompt_too_long());
    }

    /// 校验 PromptTooLong 错误变体。
    #[test]
    fn prompt_too_long_error_detection() {
        let err = super::ApiError::PromptTooLong {
            reason: "prompt is too long".to_string(),
        };
        assert!(err.is_prompt_too_long());
        assert!(!err.is_retryable());
    }

    /// 校验 MaxOutputTokens 错误变体。
    #[test]
    fn max_output_tokens_error_detection() {
        let err = super::ApiError::MaxOutputTokens {
            reason: "max_tokens exceeded".to_string(),
        };
        assert!(err.is_max_output_tokens());
        assert!(!err.is_retryable());
    }

    /// 校验 is_prompt_too_long_error 函数。
    #[test]
    fn prompt_too_long_error_string_detection() {
        assert!(super::streaming::is_prompt_too_long_error(
            "prompt is too long"
        ));
        assert!(super::streaming::is_prompt_too_long_error(
            "context_length_exceeded"
        ));
        assert!(super::streaming::is_prompt_too_long_error(
            "Request too large"
        ));
        assert!(!super::streaming::is_prompt_too_long_error(
            "rate limit exceeded"
        ));
    }

    /// 校验 reqwest 客户端构建成功。
    #[test]
    fn http_model_provider_builds_client() {
        let config = HttpProviderConfig::new(
            "test",
            "http://localhost:8080",
            "key",
            Duration::from_secs(10),
        )
        .unwrap();
        let provider = HttpModelProvider::new(config);
        assert!(provider.is_ok());
    }

    /// 校验 with_client 构建。
    #[test]
    fn http_model_provider_with_custom_client() {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        let config = HttpProviderConfig::new(
            "test",
            "http://localhost:8080",
            "key",
            Duration::from_secs(10),
        )
        .unwrap();
        let provider = HttpModelProvider::with_client(client, config);
        assert_eq!(provider.name(), "http");
    }

    // ---- Token 估算测试 ----

    /// 校验 TokenEstimator 估算英文文本。
    #[test]
    fn token_estimator_english_text() {
        let estimator = super::token_estimator::TokenEstimator::default_estimator();
        let tokens = estimator.estimate_text("hello world this is a test");
        // 26 字符 / 3.5 ≈ 8 tokens
        assert!(
            tokens >= 5 && tokens <= 15,
            "英文文本 token 估算偏差过大: {tokens}"
        );
    }

    /// 校验 TokenEstimator 估算中文文本。
    #[test]
    fn token_estimator_chinese_text() {
        let estimator = super::token_estimator::TokenEstimator::default_estimator();
        let tokens = estimator.estimate_text("你好世界");
        // 4 字符 / 3.5 ≈ 2 tokens
        assert!(
            tokens >= 1 && tokens <= 5,
            "中文文本 token 估算偏差过大: {tokens}"
        );
    }

    /// 校验 TokenEstimator 估算消息列表。
    #[test]
    fn token_estimator_messages() {
        let estimator = super::token_estimator::TokenEstimator::default_estimator();
        let messages = vec![
            Message::text(MessageRole::User, "hello"),
            Message::text(MessageRole::Assistant, "hi there"),
        ];
        let tokens = estimator.estimate_messages(&messages);
        // 应该包含系统开销 (100) + 消息开销 (4*2) + 内容
        assert!(tokens >= 100, "消息列表 token 估算过低: {tokens}");
    }

    /// 校验 MockProvider 使用 TokenEstimator 计算 usage。
    #[test]
    fn mock_provider_uses_token_estimator() {
        let provider = MockModelProvider::new();
        let request = ModelRequest::new(
            SessionId::new("session-estimator").unwrap(),
            "mock-model",
            vec![Message::text(MessageRole::User, "hello world")],
        )
        .unwrap();
        let response = provider.stream_message(request).unwrap();
        // input_tokens 应该大于消息数 (1)
        assert!(
            response.usage.input_tokens > 1,
            "input_tokens 应大于消息数: {}",
            response.usage.input_tokens
        );
    }

    // ---- JSON 解析测试 ----

    /// 校验 serde_json 提取字符串字段。
    #[test]
    fn extract_json_string_serde() {
        assert_eq!(
            super::extract_json_string(r#"{"name":"hello"}"#, "name"),
            Some("hello".to_string())
        );
    }

    /// 校验 serde_json 处理转义字符。
    #[test]
    fn extract_json_string_serde_escape() {
        assert_eq!(
            super::extract_json_string(r#"{"msg":"hello\nworld"}"#, "msg"),
            Some("hello\nworld".to_string())
        );
    }

    /// 校验 serde_json 处理嵌套 JSON。
    #[test]
    fn extract_json_string_serde_nested() {
        assert_eq!(
            super::extract_json_string(r#"{"data":{"nested":"value"},"name":"test"}"#, "name"),
            Some("test".to_string())
        );
    }

    /// 校验 serde_json 返回 None 对于无效 JSON。
    #[test]
    fn extract_json_string_serde_invalid() {
        assert_eq!(
            super::extract_json_string(r#"{"invalid": json"}"#, "invalid"),
            None
        );
    }

    /// 校验 serde_json 返回 None 对于缺失字段。
    #[test]
    fn extract_json_string_serde_missing() {
        assert_eq!(
            super::extract_json_string(r#"{"other":"value"}"#, "missing"),
            None
        );
    }

    /// 校验 serde_json 返回 None 对于类型不匹配。
    #[test]
    fn extract_json_string_serde_type_mismatch() {
        assert_eq!(super::extract_json_string(r#"{"count":42}"#, "count"), None);
    }

    /// 校验 extract_response_content 使用 serde_json 解析 tool_use。
    #[test]
    fn extract_response_content_serde_tool_use() {
        let body = r#"{"tool_use":{"id":"tool-serde","name":"Read","input":{"path":"/tmp/test"}}}"#;
        let content = extract_response_content(body).unwrap();
        assert!(matches!(
            content,
            super::ProviderAssistantContent::ToolUse {
                name,
                input_json,
                ..
            } if name == "Read" && input_json.contains("/tmp/test")
        ));
    }

    /// 校验 extract_response_content 使用 serde_json 解析文本。
    #[test]
    fn extract_response_content_serde_text() {
        let body = r#"{"content":"hello serde"}"#;
        let content = extract_response_content(body).unwrap();
        assert_eq!(
            content,
            super::ProviderAssistantContent::Text("hello serde".to_string())
        );
    }

    // ---- 错误分类测试 ----

    /// 校验所有可重试错误类型。
    #[test]
    fn all_retryable_error_types() {
        assert!(
            super::ApiError::RateLimit {
                reason: "test".to_string(),
                retry_after_seconds: None,
            }
            .is_retryable()
        );
        assert!(
            super::ApiError::Http {
                reason: "test".to_string(),
            }
            .is_retryable()
        );
        assert!(
            super::ApiError::ProviderUnavailable {
                reason: "test".to_string(),
            }
            .is_retryable()
        );
        assert!(
            super::ApiError::TimedOut {
                reason: "test".to_string(),
            }
            .is_retryable()
        );
    }

    /// 校验所有不可重试错误类型。
    #[test]
    fn all_non_retryable_error_types() {
        assert!(
            !super::ApiError::InvalidRequest {
                reason: "test".to_string(),
            }
            .is_retryable()
        );
        assert!(!super::ApiError::Cancelled.is_retryable());
        assert!(
            !super::ApiError::Parse {
                reason: "test".to_string(),
            }
            .is_retryable()
        );
    }

    /// 校验 PromptTooLong 和 MaxOutputTokens 互斥。
    #[test]
    fn error_classification_mutual_exclusion() {
        let prompt_err = super::ApiError::PromptTooLong {
            reason: "test".to_string(),
        };
        assert!(prompt_err.is_prompt_too_long());
        assert!(!prompt_err.is_max_output_tokens());
        assert!(!prompt_err.is_retryable());

        let max_err = super::ApiError::MaxOutputTokens {
            reason: "test".to_string(),
        };
        assert!(max_err.is_max_output_tokens());
        assert!(!max_err.is_prompt_too_long());
        assert!(!max_err.is_retryable());
    }

    /// 校验 Usage 总 token 计算。
    #[test]
    fn usage_total_tokens() {
        let usage = super::Usage {
            input_tokens: 100,
            output_tokens: 50,
            cache_creation_tokens: 10,
            cache_read_tokens: 5,
        };
        assert_eq!(usage.total_tokens(), 150);
    }

    /// 校验 Usage 默认值。
    #[test]
    fn usage_default() {
        let usage = super::Usage::default();
        assert_eq!(usage.total_tokens(), 0);
    }
}

pub mod memos_redis_gcra;
pub mod memos_redis_resp;
pub mod memos_redis_streams;

pub mod memos_milvus;
pub mod memos_oss;
pub mod memos_polardb;
mod memos_polardb_filter;
pub mod memos_postgres;
pub mod memos_rabbitmq;
