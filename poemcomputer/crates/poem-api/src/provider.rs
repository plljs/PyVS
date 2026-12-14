//! PoemAI API 类型定义模块。
//!
//! 本 crate 提供模型 provider 抽象、测试 provider 和 HTTP provider 边界。
//! HTTP provider 使用 reqwest 发起 HTTP 请求，支持 SSE 流式响应和自动重试；
//! 测试 provider 仅用于单元测试和 fixture。
//!
//! 文件名称：$filename
//! 作者：JensenLi
//! 时间：2026/6
//! 真实 HTTP 模型 provider。
//!
//! 基于 `reqwest` 实现 HTTPS 支持、SSE 流式解析、错误分类和重试。

use crate::{
    ApiError, ModelEffort, ModelProvider, ModelRequest, ModelStreamResponse, Usage, cloud_auth,
    resolve_applied_effort,
};
use chrono::Utc;
use poem_i18n::{t, t_with_params};
use poem_protocol::{
    ContentBlock, Message, MessageRole, OutboundAuditChannel, OutboundAuditEvent, QueryEvent,
    SessionId, ToolUse, ToolUseId, record_outbound_audit,
};
use poem_sandbox::NetworkGuard;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::{net::IpAddr, sync::OnceLock, time::Duration};
use tokio_stream::StreamExt;

/// 结构化输出 beta 头。
const STRUCTURED_OUTPUTS_BETA_HEADER: &str = "structured-outputs-2025-12-15";
const FAST_MODE_BETA_HEADER: &str = "fast-mode-2026-02-01";

/// Anthropic API 请求体。
#[derive(Debug, Clone, Serialize)]
struct AnthropicRequest {
    model: String,
    max_tokens: u32,
    messages: Vec<AnthropicMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools: Option<Vec<serde_json::Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_config: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    metadata: Option<serde_json::Value>,
    /// 扩展思考配置。
    ///
    /// 对齐 TS `utils/thinking.ts`，格式为 `{"type":"enabled","budget_tokens":10000}`。
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<serde_json::Value>,
    /// 采样温度（0.0–2.0）。
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f64>,
    /// top-p 采样参数（0.0–1.0）。
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    speed: Option<&'static str>,
}

/// Anthropic API 消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnthropicMessage {
    role: String,
    content: serde_json::Value,
}

/// Anthropic SSE 事件类型。
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum AnthropicStreamEvent {
    #[serde(rename = "message_start")]
    MessageStart { message: AnthropicMessageStart },
    #[serde(rename = "content_block_start")]
    ContentBlockStart {
        index: usize,
        content_block: AnthropicContentBlock,
    },
    #[serde(rename = "content_block_delta")]
    ContentBlockDelta { index: usize, delta: AnthropicDelta },
    #[serde(rename = "content_block_stop")]
    ContentBlockStop { index: usize },
    #[serde(rename = "message_delta")]
    MessageDelta {
        delta: AnthropicMessageDelta,
        usage: Option<AnthropicUsage>,
    },
    #[serde(rename = "message_stop")]
    MessageStop,
    #[serde(rename = "ping")]
    Ping,
    #[serde(rename = "error")]
    Error { error: AnthropicError },
}

/// Anthropic 消息开始。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct AnthropicMessageStart {
    id: String,
    #[serde(rename = "type")]
    _type: String,
    role: String,
    content: Vec<serde_json::Value>,
    model: String,
    stop_reason: Option<String>,
    usage: Option<AnthropicUsage>,
}

/// Anthropic 内容块。
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[allow(dead_code)]
enum AnthropicContentBlock {
    #[serde(rename = "text")]
    Text { text: String },
    #[serde(rename = "tool_use")]
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    #[serde(rename = "thinking")]
    Thinking {
        thinking: String,
        #[serde(default)]
        signature: String,
    },
    #[serde(rename = "redacted_thinking")]
    RedactedThinking { data: String },
}

/// Anthropic 增量。
#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
#[allow(clippy::enum_variant_names)]
enum AnthropicDelta {
    #[serde(rename = "text_delta")]
    TextDelta { text: String },
    #[serde(rename = "input_json_delta")]
    InputJsonDelta { partial_json: String },
    #[serde(rename = "thinking_delta")]
    ThinkingDelta { thinking: String },
    #[serde(rename = "signature_delta")]
    SignatureDelta { signature: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StreamContentBlock {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input_json: String,
        initial_input_json: String,
    },
    Thinking {
        thinking: String,
        state: Option<poem_protocol::ProviderReasoningState>,
    },
}

impl StreamContentBlock {
    fn into_content_block(self) -> Option<ContentBlock> {
        match self {
            StreamContentBlock::Text { text } => {
                if text.is_empty() {
                    None
                } else {
                    Some(ContentBlock::Text { text })
                }
            }
            StreamContentBlock::ToolUse {
                id,
                name,
                input_json,
                initial_input_json,
            } => {
                if name.trim().is_empty() {
                    return None;
                }
                ToolUseId::new(id).ok().map(|id| ContentBlock::ToolUse {
                    id,
                    name,
                    input_json: if input_json.is_empty() {
                        initial_input_json
                    } else {
                        input_json
                    },
                })
            }
            StreamContentBlock::Thinking {
                thinking,
                mut state,
            } => {
                if let Some(state) = state.as_mut() {
                    if state.value["type"] == "thinking" {
                        state.value["thinking"] = serde_json::json!(thinking);
                    }
                }
                if state.as_ref().is_some_and(|state| {
                    state.value["type"] == "thinking"
                        && state.value["signature"].as_str().unwrap_or("").is_empty()
                }) {
                    state = None;
                }
                if thinking.is_empty() && state.is_none() {
                    None
                } else {
                    Some(ContentBlock::Thinking { thinking, state })
                }
            }
        }
    }
}

/// Anthropic 消息增量。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
struct AnthropicMessageDelta {
    stop_reason: Option<String>,
    stop_sequence: Option<String>,
}

/// Anthropic usage。
#[derive(Debug, Deserialize, Clone)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
struct AnthropicUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
}

/// Anthropic 错误。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct AnthropicError {
    #[serde(rename = "type")]
    error_type: String,
    message: String,
}

/// Anthropic 错误响应外壳。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct AnthropicErrorEnvelope {
    #[serde(rename = "type")]
    _type: String,
    error: AnthropicError,
}

/// Anthropic 非流式响应。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct AnthropicResponse {
    id: String,
    #[serde(rename = "type")]
    _type: String,
    role: String,
    content: Vec<AnthropicContentBlock>,
    model: String,
    /// Anthropic API 返回 stop_reason（snake_case），此处显式保留原名，
    /// 覆盖 struct 级别的 rename_all = "camelCase"。
    #[serde(rename = "stop_reason")]
    stop_reason: Option<String>,
    usage: Option<AnthropicUsage>,
}

/// OpenAI chat completions 响应。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct OpenAiChatResponse {
    id: Option<String>,
    model: Option<String>,
    choices: Vec<OpenAiChoice>,
    usage: Option<OpenAiUsage>,
}

/// OpenAI choices 条目。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiChoice {
    message: Option<OpenAiMessage>,
    /// OpenAI API 返回 finish_reason（snake_case），显式保留原名。
    #[serde(rename = "finish_reason")]
    finish_reason: Option<String>,
}

/// OpenAI chat completions streaming 响应块。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct OpenAiChatStreamChunk {
    id: Option<String>,
    model: Option<String>,
    choices: Vec<OpenAiStreamChoice>,
    usage: Option<OpenAiUsage>,
}

/// OpenAI streaming choice 条目。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiStreamChoice {
    delta: Option<OpenAiStreamDelta>,
    /// OpenAI API 返回 finish_reason（snake_case），显式保留原名。
    #[serde(rename = "finish_reason")]
    finish_reason: Option<String>,
}

/// OpenAI streaming delta。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiStreamDelta {
    content: Option<serde_json::Value>,
    /// OpenAI API 返回 tool_calls（snake_case），显式保留原名。
    #[serde(rename = "tool_calls")]
    tool_calls: Option<Vec<OpenAiStreamToolCall>>,
}

/// OpenAI streaming tool_call delta。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiStreamToolCall {
    index: Option<usize>,
    id: Option<String>,
    /// OpenAI tool_call 的 type 字段（通常为 "function"），允许但不使用。
    #[serde(default, rename = "type")]
    _type: Option<String>,
    function: Option<OpenAiStreamToolFunction>,
}

/// OpenAI streaming function delta。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiStreamToolFunction {
    name: Option<String>,
    arguments: Option<String>,
}

/// OpenAI message 条目。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiMessage {
    content: Option<serde_json::Value>,
    /// OpenAI API 返回 tool_calls（snake_case），显式保留原名。
    #[serde(rename = "tool_calls")]
    tool_calls: Option<Vec<OpenAiToolCall>>,
}

/// OpenAI tool_call 条目。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiToolCall {
    id: String,
    /// OpenAI tool_call 的 type 字段（通常为 "function"），允许但不使用。
    #[serde(default, rename = "type")]
    _type: Option<String>,
    function: OpenAiToolFunction,
}

/// OpenAI function call 条目。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiToolFunction {
    name: Option<String>,
    arguments: Option<String>,
}

#[derive(Debug, Default, Clone)]
struct OpenAiStreamToolCallState {
    id: Option<String>,
    name: Option<String>,
    arguments: String,
    arguments_received: bool,
    started_emitted: bool,
    arguments_emitted: bool,
    finished_emitted: bool,
}

#[derive(Debug, Default, Clone)]
struct OpenAiStreamAccumulator {
    text: String,
    tool_calls: Vec<OpenAiStreamToolCallState>,
    stream_events: Vec<crate::ModelStreamEvent>,
}

/// OpenAI usage 字段。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OpenAiUsage {
    /// OpenAI API 返回 prompt_tokens（snake_case），显式保留原名。
    #[serde(rename = "prompt_tokens")]
    prompt_tokens: Option<u64>,
    /// OpenAI API 返回 completion_tokens（snake_case），显式保留原名。
    #[serde(rename = "completion_tokens")]
    completion_tokens: Option<u64>,
    /// DeepSeek 等返回 total_tokens，允许但不使用。
    #[serde(default, rename = "total_tokens")]
    _total_tokens: Option<u64>,
}

/// 真实 HTTP 模型 provider 配置。
#[derive(Clone)]
pub struct RealProviderConfig {
    /// Provider 名称。
    pub provider_name: String,
    /// API base URL (默认 https://api.anthropic.com)。
    pub base_url: String,
    /// API key。
    pub api_key: String,
    /// API 版本。
    pub api_version: String,
    /// 模型名称。
    pub model: String,
    /// 请求超时。
    pub timeout: Duration,
    /// HTTP/HTTPS 代理 URL。
    pub proxy_url: Option<String>,
    /// 最大重试次数。
    pub max_retries: u32,
    /// 重试间隔。
    pub retry_interval: Duration,
    /// 最大输出 token 数。
    pub max_tokens: u32,
    /// 采样温度（0.0–2.0），None 表示使用 API 默认值。
    pub temperature: Option<f64>,
    /// top-p 采样参数（0.0–1.0），None 表示使用 API 默认值。
    pub top_p: Option<f64>,
    /// 自定义请求头。
    pub extra_headers: std::collections::HashMap<String, String>,
    /// 调试模式：启用详细日志输出到 stderr。
    pub debug_mode: bool,
    /// 显式 API 格式（来自配置的 `api.format`）：`auto`/`openai`/`anthropic`/
    /// `responses`。`None` 等同于 `auto`，由 [`crate::formats::ResolvedFormat::detect`]
    /// 依据 base_url 路径与模型名解析；显式具体值优先于一切推断，避免协议切换时
    /// 把请求发往错误端点（切换模型后文本错乱的根因）。
    pub api_format: Option<String>,
    pub custom_reasoning_effort: Option<String>,
}

/// 手写 `Debug`：`api_key` 不输出明文，避免凭据经日志或 panic 信息泄露。
impl std::fmt::Debug for RealProviderConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RealProviderConfig")
            .field("provider_name", &self.provider_name)
            .field("base_url", &self.base_url)
            .field("api_key", &redact_api_key(&self.api_key))
            .field("api_version", &self.api_version)
            .field("model", &self.model)
            .field("timeout", &self.timeout)
            .field("proxy_url", &self.proxy_url)
            .field("max_retries", &self.max_retries)
            .field("retry_interval", &self.retry_interval)
            .field("max_tokens", &self.max_tokens)
            .field("temperature", &self.temperature)
            .field("top_p", &self.top_p)
            .field("extra_headers", &self.extra_headers)
            .field("debug_mode", &self.debug_mode)
            .field("api_format", &self.api_format)
            .field("custom_reasoning_effort", &self.custom_reasoning_effort)
            .finish()
    }
}

/// 凭据脱敏：非空 key 显示为 `<redacted>`，空 key 保持为空以便区分“未配置”。
fn redact_api_key(key: &str) -> &'static str {
    if key.is_empty() { "" } else { "<redacted>" }
}

#[cfg(test)]
mod debug_redaction_tests {
    use super::*;

    #[test]
    fn real_provider_config_debug_does_not_leak_api_key() {
        let config = RealProviderConfig {
            provider_name: "anthropic".into(),
            base_url: "https://api.anthropic.com".into(),
            api_key: "sk-ant-api03-SECRETVALUE123".into(),
            api_version: "2023-06-01".into(),
            model: "claude".into(),
            timeout: Duration::from_secs(5),
            proxy_url: None,
            max_retries: 0,
            retry_interval: Duration::from_secs(1),
            max_tokens: 16,
            temperature: None,
            top_p: None,
            extra_headers: Default::default(),
            debug_mode: false,
            api_format: None,
            custom_reasoning_effort: None,
        };
        let debug = format!("{config:?}");
        assert!(!debug.contains("SECRETVALUE123"), "{debug}");
        assert!(debug.contains("api_key: \"<redacted>\""), "{debug}");
        assert!(debug.contains("model: \"claude\""), "{debug}");
        assert_eq!(redact_api_key(""), "");
    }
}

/// 统一的 max_tokens 默认值，与 poem_config::schema::DEFAULT_MAX_TOKENS 保持一致。
const DEFAULT_MAX_TOKENS: u32 = 8192;

impl Default for RealProviderConfig {
    fn default() -> Self {
        Self {
            provider_name: "anthropic".to_string(),
            base_url: "https://api.anthropic.com".to_string(),
            api_key: String::new(),
            api_version: "2023-06-01".to_string(),
            model: crate::DEFAULT_MODEL_ID.to_string(),
            timeout: Duration::from_secs(300),
            proxy_url: None,
            max_retries: 10,
            retry_interval: Duration::from_millis(5000),
            max_tokens: DEFAULT_MAX_TOKENS,
            temperature: None,
            top_p: None,
            extra_headers: std::collections::HashMap::new(),
            debug_mode: false,
            api_format: None,
            custom_reasoning_effort: None,
        }
    }
}

impl RealProviderConfig {
    /// 渲染脱敏摘要。
    pub fn render_redacted(&self) -> String {
        format!(
            "provider={};base_url={};model={};api_key=<redacted>",
            self.provider_name, self.base_url, self.model
        )
    }

    /// 创建配置，自动填充 provider 默认 base_url。
    ///
    /// 如果 `base_url` 为空或为默认 Anthropic URL，会根据 `provider_name` 自动选择合适的 base_url。
    pub fn with_provider_defaults(mut self) -> Self {
        if self.base_url.trim().is_empty() || self.base_url == "https://api.anthropic.com" {
            self.base_url = default_base_url_for_provider(&self.provider_name).to_string();
        }
        self
    }
}

fn is_reserved_provider_header(key: &str) -> bool {
    matches!(
        key.trim().to_ascii_lowercase().as_str(),
        "authorization"
            | "x-api-key"
            | "anthropic-version"
            | "content-type"
            | "host"
            | "proxy-authorization"
            | "traceparent"
            | "tracestate"
    )
}

/// 真实 HTTP 模型 provider。
#[derive(Debug, Clone)]
pub struct RealModelProvider {
    config: RealProviderConfig,
    client: Client,
    network_guard: Option<NetworkGuard>,
    responses_required: std::sync::Arc<std::sync::RwLock<std::collections::HashSet<String>>>,
}

impl RealModelProvider {
    /// 创建真实模型 provider。
    pub fn new(config: RealProviderConfig) -> Result<Self, ApiError> {
        let provider_name = config.provider_name.trim().to_ascii_lowercase();
        let base_url = config.base_url.trim().trim_end_matches('/');
        // Azure/Foundry 的 base_url 必须是资源端点（如 https://myresource.openai.azure.com）。
        // 如果用户未提供真实 base_url（仍为默认占位根），拒绝执行而非发送到无效 URL。
        if (provider_name == "azure"
            && (base_url == "https://resources.openai.azure.com" || base_url.is_empty()))
            || (provider_name == "foundry"
                && (base_url == "https://resources.services.ai.azure.com" || base_url.is_empty()))
        {
            return Err(ApiError::InvalidRequest {
                reason: t_with_params(
                    "api.azureFoundryNeedsBaseUrl",
                    &[("provider_name", config.provider_name.as_str())],
                ),
            });
        }
        let mut config = config;
        let configured_max_tokens = config.max_tokens;
        config.max_tokens = config
            .max_tokens
            .clamp(1, crate::MAX_PROVIDER_MAX_TOKENS as u32);
        if configured_max_tokens != config.max_tokens {
            tracing::warn!(
                configured = configured_max_tokens,
                effective = config.max_tokens,
                max = crate::MAX_PROVIDER_MAX_TOKENS,
                "clamped provider max_tokens to the supported range"
            );
        }
        // Azure/Foundry 默认 api-version（如果用户未设置）
        if (provider_name == "azure" || provider_name == "foundry")
            && config.api_version == "2023-06-01"
        {
            config.api_version = "2024-10-21".to_string();
        }
        let mut client_builder = Client::builder()
            .timeout(config.timeout)
            .connect_timeout(config.timeout.min(Duration::from_secs(15)))
            .redirect(reqwest::redirect::Policy::none());
        if is_loopback_base_url(&config.base_url) {
            client_builder = client_builder.no_proxy();
        } else if let Some(proxy_url) = config
            .proxy_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let proxy = reqwest::Proxy::all(proxy_url).map_err(|e| ApiError::Http {
                // 保持诊断信息与语言环境无关。`ApiError::Display` 是面向开发者的稳定格式，
                // 不应随界面语言变化；本地化展示可以翻译错误代码。
                reason: format!("HTTP proxy configuration failed: {e}"),
            })?;
            client_builder = client_builder.proxy(proxy);
            record_outbound_audit(
                OutboundAuditEvent::new(
                    OutboundAuditChannel::Proxy,
                    "configure",
                    config.base_url.clone(),
                    "configured",
                )
                .with_transport("http_proxy"),
            );
        }
        let client = client_builder.build().map_err(|e| ApiError::Http {
            reason: t_with_params("api.createHttpClientFailed", &[("error", &e.to_string())]),
        })?;
        Ok(Self {
            config,
            client,
            network_guard: None,
            responses_required: Default::default(),
        })
    }

    /// 附加 CLI、TUI 和 GUI 共用的网络沙箱门禁。
    pub fn with_network_guard(mut self, network_guard: NetworkGuard) -> Self {
        self.network_guard = Some(network_guard);
        self
    }

    fn check_network_egress(&self, url: &str) -> Result<(), ApiError> {
        let Some(network_guard) = &self.network_guard else {
            return Ok(());
        };
        network_guard
            .check_url(url)
            .map_err(|error| ApiError::Http {
                reason: format!("network sandbox denied model API request to {url}: {error}"),
            })
    }

    /// 返回配置脱敏摘要。
    pub fn render_redacted_config(&self) -> String {
        self.config.render_redacted()
    }

    /// 返回 provider 名称。
    pub fn name(&self) -> &str {
        &self.config.provider_name
    }

    /// 用于隔离进程内响应缓存条目的稳定、不可逆命名空间。
    pub fn response_cache_namespace(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        for value in [
            self.config.provider_name.as_str(),
            self.config.base_url.as_str(),
            self.config.api_key.as_str(),
        ] {
            hasher.update((value.len() as u64).to_le_bytes());
            hasher.update(value.as_bytes());
        }
        if let Some(level) = self.config.custom_reasoning_effort.as_ref() {
            hasher.update(b"custom_reasoning_effort");
            hasher.update(level.as_bytes());
        }
        format!("{:x}", hasher.finalize())
    }

    /// 返回模型名称。
    pub fn model(&self) -> &str {
        &self.config.model
    }

    /// 如果 debug_mode 开启，输出调试信息。
    ///
    /// 注意：在 TUI 模式下，eprintln! 会与 ratatui 的交替屏幕模式冲突，
    /// 导致输出被遮挡。因此 debug 日志应该通过全局 logger 写入文件，
    /// 而不是输出到终端。
    ///
    /// 这里保留 eprintln! 仅用于非 TUI 模式的调试，
    /// TUI 模式下应该设置 debug_mode = false 或使用文件日志。
    fn debug_log(&self, tag: &str, message: &str) {
        if self.config.debug_mode {
            let sanitized = poem_secrets::sanitize(message);
            // 检查是否在 TUI 模式下（通过环境变量检测）
            // 如果 POEM_TUI_MODE=1，则不输出到终端
            if std::env::var("POEM_TUI_MODE").is_ok() {
                // tracing subscriber 由宿主安装；库层不依赖 poem-cli 也能写入同一日志管线。
                tracing::debug!(provider = %self.name(), tag, message = %sanitized);
                return;
            }
            // 脱敏：任何含 API key / token 模式的字段在写入 stderr 前统一清理，
            // 防止 debug 日志泄露密钥。接入 poem-secrets 的 sanitize。
            eprintln!("[DEBUG] [{tag}] {sanitized}");
        }
    }

    /// 执行 Anthropic 非流式请求并返回响应 `content` 原始 JSON 块。
    ///
    /// 对齐 TS `queryModelWithStreaming` 子查询路径，保留 `web_search_tool_result` 等
    /// 服务端工具块；不会把它们降级为客户端 `tool_use`。
    pub fn complete_anthropic_raw_content(
        &self,
        mut request: crate::ModelRequest,
    ) -> Result<Vec<serde_json::Value>, ApiError> {
        if self.uses_openai_compatible_format() || self.uses_bedrock_runtime() {
            return Err(ApiError::ProviderUnavailable {
                reason: t("api.serverWebsearchAnthropicOnly"),
            });
        }
        request.stream = true;
        if let Some(level) = self.config.custom_reasoning_effort.as_ref() {
            crate::custom_reasoning::validate_model_level(&request.model, level)?;
        }
        if request.messages.iter().flat_map(|m|&m.content).any(|b|matches!(b,ContentBlock::Audio{media_type,..} if self.resolved_format(&request.model)!=crate::formats::ApiFormat::OpenAiChat || !matches!(media_type.as_str(),"audio/wav"|"audio/mpeg"|"audio/mp3"))) {
            return Err(ApiError::InvalidRequest {reason:"该协议或音频格式不支持原生音频输入，请配置语音转写兜底 API".into()});
        }
        request.messages = crate::formats::normalize::normalize_history_for_protocol(
            self.resolved_format(&request.model),
            &request.messages,
        )
        .map_err(|reason| ApiError::InvalidRequest { reason })?;
        request.model = resolve_model_id_for_provider(&request.model, &self.config.provider_name);
        let url = self.messages_endpoint();
        self.check_network_egress(&url)?;
        let body = self.build_request(&request);
        let headers = self.build_headers(&request);
        self.complete_anthropic_raw_content_via_http(&url, &headers, &body, &request)
    }

    fn complete_anthropic_raw_content_via_http(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        body: &AnthropicRequest,
        request: &ModelRequest,
    ) -> Result<Vec<serde_json::Value>, ApiError> {
        self.debug_log("HTTP_REQUEST", &format!("POST {} (raw content)", url));
        let request_start = std::time::Instant::now();
        let provider = self.clone();
        let url = url.to_string();
        let headers = headers.clone();
        let body = body.clone();
        let request = request.clone();
        let debug_mode = self.config.debug_mode;
        let run = async move {
            let response = select_or_cancel(
                provider
                    .client
                    .post(&url)
                    .headers(headers)
                    .json(&body)
                    .send(),
                &request,
            )
            .await?
            .map_err(|e| {
                if debug_mode && std::env::var_os("POEM_TUI_MODE").is_none() {
                    eprintln!("[DEBUG] [HTTP_ERROR] send error: {e}");
                }
                classify_reqwest_error(e)
            })?;
            let status = response.status();
            if debug_mode && std::env::var_os("POEM_TUI_MODE").is_none() {
                eprintln!(
                    "[DEBUG] [HTTP_RESPONSE] status={} elapsed={:?}",
                    status,
                    request_start.elapsed()
                );
            }
            if !status.is_success() {
                let response_body = select_or_cancel(response.text(), &request)
                    .await?
                    .map_err(classify_reqwest_error)?;
                if debug_mode && std::env::var_os("POEM_TUI_MODE").is_none() {
                    eprintln!(
                        "[DEBUG] [HTTP_ERROR] status={} body={}",
                        status,
                        &response_body[..response_body.len().min(500)]
                    );
                }
                return Err(classify_http_status(status.as_u16(), &response_body, None));
            }
            // Some gateways ignore stream=true and still return a complete JSON reply.
            if response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_some_and(|value| value.contains("application/json"))
            {
                let text = select_or_cancel(response.text(), &request)
                    .await?
                    .map_err(classify_reqwest_error)?;
                return parse_anthropic_response_content_blocks(&text);
            }
            let mut stream = response.bytes_stream();
            let mut utf8 = crate::streaming::Utf8StreamDecoder::default();
            let mut buffer = String::new();
            let mut collector = crate::streaming::RawAnthropicStream::default();
            while let Some(chunk) =
                read_model_chunk(&mut stream, &request, provider.config.timeout).await?
            {
                utf8.push(&chunk.map_err(classify_reqwest_error)?, &mut buffer)?;
                while let Some(end) = find_sse_event_boundary(&buffer) {
                    let frame: String = buffer.drain(..end).collect();
                    let data = frame
                        .lines()
                        .filter_map(|line| {
                            line.strip_prefix("data:")
                                .map(|value| value.strip_prefix(' ').unwrap_or(value))
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !data.is_empty() && collector.accept(&data)? {
                        return collector.finish();
                    }
                }
            }
            utf8.finish()?;
            let data = buffer
                .lines()
                .filter_map(|line| {
                    line.strip_prefix("data:")
                        .map(|value| value.strip_prefix(' ').unwrap_or(value))
                })
                .collect::<Vec<_>>()
                .join("\n");
            if !data.is_empty() {
                collector.accept(&data)?;
            }
            collector.finish()
        };
        match tokio::runtime::Handle::try_current() {
            Ok(handle) => handle.block_on(run),
            Err(_) => {
                let rt = tokio::runtime::Runtime::new().map_err(|e| ApiError::Http {
                    reason: t_with_params(
                        "api.createTokioRuntimeFailed",
                        &[("error", &e.to_string())],
                    ),
                })?;
                rt.block_on(run)
            }
        }
    }

    /// 按旧版 TypeScript 的 `getAPIEndpoint()` 规则构造 Anthropic 消息接口地址。
    fn messages_endpoint(&self) -> String {
        messages_endpoint_from_base_url(&self.config.base_url)
    }

    /// 按旧版 TypeScript 的 `getAPIEndpoint()` 规则构造 OpenAI chat completions 接口地址。
    ///
    /// Azure OpenAI / Azure AI Foundry 走专用 URL 构造（含 api-version 查询参数）。
    fn chat_completions_endpoint(&self) -> String {
        if is_azure_provider(&self.config.provider_name)
            || is_foundry_provider(&self.config.provider_name)
        {
            azure_foundry_chat_completions_url(
                &self.config.base_url,
                &self.config.model,
                &self.config.api_version,
            )
        } else {
            chat_completions_endpoint_from_base_url(&self.config.base_url)
        }
    }

    /// 解析当前请求最终使用的协议格式（Anthropic / OpenAI-chat / Responses）。
    ///
    /// 统一走 [`crate::formats::ResolvedFormat::detect`]，优先级为：
    /// 显式 `api.format`（`auto` 透传检测）> base_url 路径 > Responses 原生模型名
    /// > provider 家族回退。Bedrock 走 Anthropic 协议但用 SigV4，单独判定。
    fn resolved_format(&self, model: &str) -> crate::formats::ApiFormat {
        if self
            .responses_required
            .read()
            .is_ok_and(|models| models.contains(model))
        {
            return crate::formats::ApiFormat::OpenAiResponses;
        }
        crate::formats::ResolvedFormat::detect(
            self.config.api_format.as_deref(),
            &self.config.base_url,
            &self.config.provider_name,
            model,
        )
        .format
    }

    /// 判断当前 provider 是否走 OpenAI-compatible 请求格式。
    fn uses_openai_compatible_format(&self) -> bool {
        self.resolved_format(&self.config.model).is_openai()
    }

    /// 判断当前 provider 是否走 AWS Bedrock Runtime InvokeModel。
    fn uses_bedrock_runtime(&self) -> bool {
        is_bedrock_provider(&self.config.provider_name)
    }

    /// 判断当前请求是否走 OpenAI Responses API（`/v1/responses`）。
    fn uses_responses_format(&self, request: &ModelRequest) -> bool {
        self.resolved_format(&request.model).is_responses()
    }

    /// 构造 OpenAI Responses API 请求体。
    fn build_responses_request(
        &self,
        request: &ModelRequest,
    ) -> Result<serde_json::Value, ApiError> {
        crate::formats::responses::build_responses_request(request, &self.config)
    }

    async fn execute_responses_request(
        &self,
        request: &ModelRequest,
        callback: Option<&mut crate::ModelEventCallback<'_>>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let url = self.responses_endpoint();
        let body = self.build_responses_request(request)?;
        self.debug_log(
            "RESPONSES_PATH",
            &format!("build_responses_request done, url={}", url),
        );
        let headers = build_openai_headers(&self.config, request.trace_context.as_ref());
        if request.stream {
            return if let Some(callback) = callback {
                self.do_stream_responses_request(&url, &headers, &body, request, Some(callback))
                    .await
            } else {
                self.execute_model_request_with_retries(request, || {
                    self.do_stream_responses_request(&url, &headers, &body, request, None)
                })
                .await
            };
        }
        return self
            .execute_model_request_with_retries(request, || {
                self.do_non_stream_responses_request(&url, &headers, &body, request)
            })
            .await;
    }

    /// Responses API 接口地址。
    fn responses_endpoint(&self) -> String {
        crate::formats::responses::responses_endpoint_from_base_url(&self.config.base_url)
    }

    /// 构造 Anthropic 请求体。
    fn build_request(&self, request: &ModelRequest) -> AnthropicRequest {
        let mut system_text = None;
        let mut messages = Vec::new();

        if let Some(system) = request
            .system_prompt
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            system_text = Some(system.to_string());
        }
        for msg in &request.messages {
            match msg.role {
                MessageRole::System => {
                    if system_text.is_none() {
                        let text = msg.text_content();
                        if !text.is_empty() {
                            system_text = Some(text);
                        }
                    }
                }
                _ => {
                    let content = self.build_content_value_for_model(&msg.content, &request.model);
                    if content.as_array().is_some_and(|blocks| blocks.is_empty()) {
                        continue;
                    }
                    messages.push(AnthropicMessage {
                        role: msg.role.as_str().to_string(),
                        content,
                    });
                }
            }
        }

        // === 提示缓存断点 ===
        // 对齐 TS prompt caching 行为：在 system prompt 和工具定义末尾
        // 添加 cache_control: {"type": "ephemeral"}，使服务端缓存这些稳定前缀。
        // 这可以显著减少重复请求的 input token 计费。
        // 仅在消息数 > 1 时添加（单轮对话无需缓存）
        let should_add_cache_breakpoints = messages.len() > 1;

        let mut body = AnthropicRequest {
            model: request.model.clone(),
            max_tokens: self.config.max_tokens,
            messages,
            system: system_text,
            stream: Some(request.stream),
            effort: resolve_applied_effort(&request.model, request.effort.as_ref())
                .as_ref()
                .map(model_effort_json_value),
            tools: {
                let mut tool_values: Vec<serde_json::Value> = request
                    .tools
                    .iter()
                    .map(|tool| {
                        let input_schema =
                            serde_json::from_str::<serde_json::Value>(&tool.input_schema_json)
                                .unwrap_or_else(|_| serde_json::json!({}));
                        let mut value = serde_json::json!({
                            "name": &tool.name,
                            "description": &tool.description,
                            "input_schema": input_schema,
                        });
                        if tool.defer_loading
                            && request.extra_anthropic_tools.iter().any(|extra| {
                                extra
                                    .get("type")
                                    .and_then(serde_json::Value::as_str)
                                    .is_some_and(|kind| kind.starts_with("tool_search_"))
                            })
                            && let Some(object) = value.as_object_mut()
                        {
                            object
                                .insert("defer_loading".to_string(), serde_json::Value::Bool(true));
                        }
                        value
                    })
                    .collect();
                tool_values.extend(request.extra_anthropic_tools.clone());

                // 在最后一个工具定义添加 cache breakpoint
                if should_add_cache_breakpoints && !tool_values.is_empty() {
                    if let Some(last_tool) = tool_values.last_mut() {
                        if let Some(obj) = last_tool.as_object_mut() {
                            obj.insert(
                                "cache_control".to_string(),
                                serde_json::json!({"type": "ephemeral"}),
                            );
                        }
                    }
                }

                if tool_values.is_empty() {
                    None
                } else {
                    Some(tool_values)
                }
            },
            output_config: request_output_config(request),
            metadata: request_metadata(request),
            thinking: Self::anthropic_thinking_param(&request.model, &request.thinking_config)
                .and_then(|value| serde_json::from_str(&value).ok()),
            temperature: Self::anthropic_sampling_param(
                &request.model,
                &request.thinking_config,
                self.config.temperature,
            ),
            top_p: Self::anthropic_sampling_param(
                &request.model,
                &request.thinking_config,
                self.config.top_p,
            ),
            speed: (request.fast_mode && self.supports_fast_mode_transport()).then_some("fast"),
        };
        if let Some(thinking) = body.thinking.as_mut() {
            if thinking["type"] == "enabled" {
                let budget = thinking["budget_tokens"]
                    .as_u64()
                    .unwrap_or(0)
                    .min(u64::from(body.max_tokens.saturating_sub(1)));
                if budget < 1024 {
                    body.thinking = None;
                } else {
                    thinking["budget_tokens"] = serde_json::json!(budget);
                }
            }
        }
        if let Some(level) = self.config.custom_reasoning_effort.as_ref() {
            body.effort = None;
            let output = body
                .output_config
                .get_or_insert_with(|| serde_json::json!({}));
            output["effort"] = serde_json::json!(level);
            let model = request.model.to_ascii_lowercase();
            if model.contains("4-6") || model.contains("4.6") || model.contains("-5") {
                body.thinking = Some(serde_json::json!({"type": "adaptive"}));
            }
            body.temperature = None;
            body.top_p = None;
        }
        body
    }

    fn supports_fast_mode_transport(&self) -> bool {
        !self.uses_openai_compatible_format()
            && !self.uses_bedrock_runtime()
            && !matches!(
                self.config.provider_name.to_ascii_lowercase().as_str(),
                "vertex" | "foundry" | "azure"
            )
    }

    fn anthropic_model_supports_thinking(model: &str) -> bool {
        let normalized = model.to_ascii_lowercase();
        normalized.contains("claude") && !normalized.contains("legacy")
    }

    fn anthropic_thinking_param(
        model: &str,
        thinking: &crate::thinking::ThinkingConfig,
    ) -> Option<String> {
        Self::anthropic_model_supports_thinking(model)
            .then(|| thinking.to_api_param())
            .flatten()
    }

    fn anthropic_sampling_param(
        model: &str,
        thinking: &crate::thinking::ThinkingConfig,
        value: Option<f64>,
    ) -> Option<f64> {
        if thinking.is_enabled() || !Self::anthropic_model_supports_thinking(model) {
            None
        } else {
            value
        }
    }

    #[cfg(test)]
    fn build_content_value(&self, blocks: &[ContentBlock]) -> serde_json::Value {
        self.build_content_value_for_model(blocks, &self.config.model)
    }

    fn build_content_value_for_model(
        &self,
        blocks: &[ContentBlock],
        model: &str,
    ) -> serde_json::Value {
        if blocks.len() == 1
            && let ContentBlock::Text { text } = &blocks[0]
        {
            return serde_json::Value::String(text.clone());
        }

        let values: Vec<serde_json::Value> = blocks
            .iter()
            // Canonical thoughts have no provider signature. Sending them as
            // Anthropic thinking blocks makes cross-protocol replay invalid.
            .filter(|block| match block {
                ContentBlock::Thinking {
                    state: Some(state), ..
                } => {
                    state.format == "anthropic"
                        && state.scope
                            == crate::formats::convert::reasoning_scope(
                                &self.config,
                                model,
                                "anthropic",
                            )
                }
                ContentBlock::Thinking { .. } => false,
                _ => true,
            })
            .map(|block| match block {
                ContentBlock::Text { text } => {
                    serde_json::json!({
                        "type": "text",
                        "text": text
                    })
                }
                ContentBlock::ToolUse {
                    id,
                    name,
                    input_json,
                } => {
                    let input: serde_json::Value =
                        serde_json::from_str(input_json).unwrap_or(serde_json::json!({}));
                    serde_json::json!({
                        "type": "tool_use",
                        "id": id.as_str(),
                        "name": name,
                        "input": input
                    })
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id.as_str(),
                        "content": content,
                        "is_error": is_error
                    })
                }
                ContentBlock::ToolResultBlocks {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": tool_use_id.as_str(),
                        "content": build_tool_result_content_blocks_value(content, *is_error),
                        "is_error": is_error
                    })
                }
                ContentBlock::Image {
                    media_type, data, ..
                } => {
                    serde_json::json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": media_type,
                            "data": data
                        }
                    })
                }
                ContentBlock::Thinking {
                    state: Some(state), ..
                } => state.value.clone(),
                ContentBlock::Thinking { .. } => serde_json::Value::Null,
                ContentBlock::Audio { .. } => {
                    serde_json::json!({"type":"text","text":"[音频需要配置语音转写 API]"})
                }
                ContentBlock::Document { media_type, data } => {
                    serde_json::json!({
                        "type": "document",
                        "source": {
                            "type": "base64",
                            "media_type": media_type,
                            "data": data
                        }
                    })
                }
            })
            .collect();

        serde_json::Value::Array(values)
    }

    /// 构造请求头。
    fn build_headers(&self, request: &ModelRequest) -> reqwest::header::HeaderMap {
        let mut headers = reqwest::header::HeaderMap::new();

        // === 安全的 HeaderValue 构造 ===
        // HeaderValue::from_str 只接受可见 ASCII 字符，如果 api_key 包含非 ASCII 字符会返回错误。
        // 使用 safe 模式而非 unwrap，避免 panic 导致后台查询线程崩溃。
        match reqwest::header::HeaderValue::from_str(&self.config.api_key) {
            Ok(value) => {
                headers.insert("x-api-key", value);
            }
            Err(e) => {
                // API key 包含非法字符时记录警告，使用空字符串作为 fallback
                // 这会导致 API 认证失败，但不会 panic
                if std::env::var_os("POEM_TUI_MODE").is_none() {
                    eprintln!(
                        "[WARNING] API key contains invalid characters for HTTP header: {}",
                        e
                    );
                }
                headers.insert(
                    "x-api-key",
                    reqwest::header::HeaderValue::from_static("invalid-key"),
                );
            }
        }

        match reqwest::header::HeaderValue::from_str(&self.config.api_version) {
            Ok(value) => {
                headers.insert("anthropic-version", value);
            }
            Err(e) => {
                if std::env::var_os("POEM_TUI_MODE").is_none() {
                    eprintln!(
                        "[WARNING] API version contains invalid characters for HTTP header: {}",
                        e
                    );
                }
                headers.insert(
                    "anthropic-version",
                    reqwest::header::HeaderValue::from_static("2023-01-01"),
                );
            }
        }

        headers.insert(
            "content-type",
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        for (key, value) in &self.config.extra_headers {
            if is_reserved_provider_header(key) {
                continue;
            }
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(key.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                headers.insert(name, val);
            }
        }
        append_structured_output_beta_header(&mut headers, request);
        append_trace_context_headers(&mut headers, request.trace_context.as_ref());
        headers
    }

    /// 发送流式请求并返回事件流。
    pub async fn stream_message_async(
        &self,
        request: ModelRequest,
    ) -> Result<ModelStreamResponse, ApiError> {
        self.stream_message_async_with_callback(request, None).await
    }

    async fn stream_message_async_with_callback(
        &self,
        mut request: ModelRequest,
        callback: Option<&mut crate::ModelEventCallback<'_>>,
    ) -> Result<ModelStreamResponse, ApiError> {
        if self.config.api_key.trim().is_empty() {
            return Err(ApiError::InvalidRequest {
                reason: "API key must not be empty".to_string(),
            });
        }
        if reqwest::header::HeaderValue::from_str(self.config.api_key.trim()).is_err() {
            return Err(ApiError::InvalidRequest {
                reason: "API key contains invalid HTTP header characters".to_string(),
            });
        }
        if request.messages.iter().flat_map(|m|&m.content).any(|b|matches!(b,ContentBlock::Audio{media_type,..} if self.resolved_format(&request.model)!=crate::formats::ApiFormat::OpenAiChat || !matches!(media_type.as_str(),"audio/wav"|"audio/mpeg"|"audio/mp3"))) {
            return Err(ApiError::InvalidRequest {reason:"该协议或音频格式不支持原生音频输入，请配置语音转写兜底 API".into()});
        }
        request.messages = crate::formats::normalize::normalize_history_for_protocol(
            self.resolved_format(&request.model),
            &request.messages,
        )
        .map_err(|reason| ApiError::InvalidRequest { reason })?;
        request.model = resolve_model_id_for_provider(&request.model, &self.config.provider_name);
        let callback = callback;
        self.debug_log(
            "API_REQUEST",
            &format!(
                "provider={} model={} stream={} messages={} tools={}",
                self.config.provider_name,
                request.model,
                request.stream,
                request.messages.len(),
                request.tools.len()
            ),
        );

        if self.uses_bedrock_runtime() {
            let credentials = resolve_aws_bedrock_credentials(&self.config)?;
            if request.stream {
                let (url, headers, body_bytes) =
                    self.build_bedrock_stream_request_parts(&request, &credentials)?;
                return if let Some(callback) = callback {
                    self.do_stream_bedrock_request(
                        &url,
                        &headers,
                        &body_bytes,
                        &request,
                        Some(callback),
                    )
                    .await
                } else {
                    self.execute_model_request_with_retries(&request, || {
                        self.do_stream_bedrock_request(&url, &headers, &body_bytes, &request, None)
                    })
                    .await
                };
            }
            let (url, headers, body) =
                self.build_bedrock_invoke_request_parts(&request, &credentials)?;
            return self
                .execute_model_request_with_retries(&request, || {
                    self.do_non_stream_anthropic_json_request(&url, &headers, &body, &request)
                })
                .await;
        }
        if self.uses_responses_format(&request) {
            return self.execute_responses_request(&request, callback).await;
        }
        if self.uses_openai_compatible_format() {
            self.debug_log(
                "OPENAI_PATH",
                "entering uses_openai_compatible_format branch",
            );
            let url = self.chat_completions_endpoint();
            let body = build_openai_chat_request(&request, &self.config)?;
            self.debug_log(
                "OPENAI_PATH",
                &format!("build_openai_chat_request done, url={}", url),
            );
            let headers = build_openai_headers(&self.config, request.trace_context.as_ref());
            let mut callback = callback;
            let result = if request.stream {
                if let Some(ref mut callback) = callback {
                    self.stream_with_callback_retries(
                        &url,
                        &headers,
                        CallbackStreamTarget::OpenAi { body: &body },
                        &request,
                        &mut **callback,
                    )
                    .await
                } else {
                    self.execute_model_request_with_retries(&request, || {
                        self.do_stream_openai_request(&url, &headers, &body, &request, None)
                    })
                    .await
                }
            } else {
                self.execute_model_request_with_retries(&request, || {
                    self.do_non_stream_openai_request(&url, &headers, &body, &request)
                })
                .await
            };
            // Retry only a rejected request whose error identifies Responses input.
            if result
                .as_ref()
                .is_err_and(|error| requires_responses_input(error))
            {
                tracing::info!(model = %request.model, "Gateway requires Responses input; retrying rejected Chat request with Responses protocol");
                let response = self.execute_responses_request(&request, callback).await;
                if response.is_ok() {
                    if let Ok(mut models) = self.responses_required.write() {
                        models.insert(request.model.clone());
                    }
                }
                return response;
            }
            return result;
        }

        let url = self.messages_endpoint();
        let body = self.build_request(&request);
        let headers = self.build_headers(&request);

        if let Some(callback) = callback {
            return self
                .stream_with_callback_retries(
                    &url,
                    &headers,
                    CallbackStreamTarget::Anthropic { body: &body },
                    &request,
                    callback,
                )
                .await;
        }

        self.execute_model_request_with_retries(&request, || {
            self.do_stream_request(&url, &headers, &body, &request, None)
        })
        .await
    }

    async fn execute_model_request_with_retries<F, Fut>(
        &self,
        request: &ModelRequest,
        mut operation: F,
    ) -> Result<ModelStreamResponse, ApiError>
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = Result<ModelStreamResponse, ApiError>>,
    {
        let mut last_error = None;
        let mut retry_events = Vec::new();
        for attempt in 0..=self.config.max_retries {
            if request.is_cancelled() {
                return Err(ApiError::Cancelled);
            }
            if attempt > 0 {
                let retry_delay = retry_delay_for_attempt(self.config.retry_interval, attempt);
                self.debug_log(
                    "API_RETRY",
                    &format!(
                        "attempt {}/{} after {:?}",
                        attempt + 1,
                        self.config.max_retries,
                        retry_delay
                    ),
                );
                sleep_or_cancel(retry_delay, &request).await?;
            }

            match operation().await {
                Ok(response) => {
                    self.debug_log(
                        "API_RESPONSE",
                        &format!(
                            "status=OK input_tokens={} output_tokens={}",
                            response.usage.input_tokens, response.usage.output_tokens
                        ),
                    );
                    return Ok(Self::attach_retry_events(response, retry_events));
                }
                Err(e) => {
                    self.debug_log(
                        "API_ERROR",
                        &format!("attempt {} error: {}", attempt + 1, e),
                    );
                    if !e.is_retryable() || attempt >= self.config.max_retries {
                        return Err(e);
                    }
                    tracing::warn!(
                        "{}",
                        t_with_params(
                            "api.providerRetryLog",
                            &[
                                ("attempt", &(attempt + 1).to_string()),
                                ("max_retries", &self.config.max_retries.to_string()),
                                (
                                    "interval_ms",
                                    &retry_delay_for_attempt(
                                        self.config.retry_interval,
                                        attempt + 1
                                    )
                                    .as_millis()
                                    .to_string()
                                ),
                                ("error", &e.to_string()),
                            ],
                        )
                    );
                    retry_events.push(QueryEvent::Transition {
                        reason: format!(
                            "api_retry: provider={} retry={}/{} wait_ms={} error={}",
                            self.config.provider_name,
                            attempt + 1,
                            self.config.max_retries,
                            retry_delay_for_attempt(self.config.retry_interval, attempt + 1)
                                .as_millis(),
                            e
                        ),
                        attempt: Some(attempt + 1),
                    });
                    last_error = Some(e);
                }
            }
        }

        Err(last_error.unwrap_or(ApiError::ProviderUnavailable {
            reason: t("api.retryExhausted"),
        }))
    }

    fn attach_retry_events(
        mut response: ModelStreamResponse,
        retry_events: Vec<QueryEvent>,
    ) -> ModelStreamResponse {
        if retry_events.is_empty() {
            return response;
        }
        let insert_at = response
            .events
            .iter()
            .position(|event| !matches!(event, QueryEvent::Started { .. }))
            .unwrap_or(response.events.len());
        response.events.splice(insert_at..insert_at, retry_events);
        response
    }

    /// 构造 AWS Bedrock Runtime InvokeModel 请求组件。
    fn build_bedrock_invoke_request_parts(
        &self,
        request: &ModelRequest,
        credentials: &cloud_auth::AwsCredentials,
    ) -> Result<(String, reqwest::header::HeaderMap, AnthropicRequest), ApiError> {
        let region = cloud_auth::aws_region_from_env_or_base_url(&self.config.base_url)
            .ok_or_else(|| ApiError::ProviderUnavailable {
                reason: "AWS Bedrock region missing: set AWS_REGION/AWS_DEFAULT_REGION or use a bedrock-runtime regional endpoint".to_string(),
            })?;
        let url = cloud_auth::bedrock_invoke_model_endpoint(&self.config.base_url, &request.model);
        let mut body = self.build_request(request);
        body.stream = Some(false);
        let body_bytes = serde_json::to_vec(&body).map_err(|error| {
            let error = error.to_string();
            ApiError::InvalidRequest {
                reason: t_with_params(
                    "api.serializeBedrockRequestFailed",
                    &[("error", error.as_str())],
                ),
            }
        })?;
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            "content-type",
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        headers.insert(
            "accept",
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        for (key, value) in &self.config.extra_headers {
            if is_reserved_provider_header(key) {
                continue;
            }
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(key.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                headers.insert(name, val);
            }
        }
        append_trace_context_headers(&mut headers, request.trace_context.as_ref());
        let signed = cloud_auth::sign_bedrock_request(
            &url,
            &region,
            &body_bytes,
            headers,
            credentials,
            Utc::now(),
        )
        .map_err(|error| ApiError::ProviderUnavailable {
            reason: format!("AWS Bedrock SigV4 signing failed: {error}"),
        })?;
        Ok((url, signed.headers, body))
    }

    /// 构造 AWS Bedrock InvokeModelWithResponseStream 请求组件。
    fn build_bedrock_stream_request_parts(
        &self,
        request: &ModelRequest,
        credentials: &cloud_auth::AwsCredentials,
    ) -> Result<(String, reqwest::header::HeaderMap, Vec<u8>), ApiError> {
        let region = cloud_auth::aws_region_from_env_or_base_url(&self.config.base_url)
            .ok_or_else(|| ApiError::ProviderUnavailable {
                reason: "AWS Bedrock region missing: set AWS_REGION/AWS_DEFAULT_REGION or use a bedrock-runtime regional endpoint".to_string(),
            })?;
        let url = cloud_auth::bedrock_invoke_model_with_response_stream_endpoint(
            &self.config.base_url,
            &request.model,
        );
        let mut body = self.build_request(request);
        body.stream = Some(true);
        let body_bytes = serde_json::to_vec(&body).map_err(|error| {
            let error = error.to_string();
            ApiError::InvalidRequest {
                reason: t_with_params(
                    "api.serializeBedrockStreamRequestFailed",
                    &[("error", error.as_str())],
                ),
            }
        })?;
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert(
            "content-type",
            reqwest::header::HeaderValue::from_static("application/json"),
        );
        headers.insert(
            "accept",
            reqwest::header::HeaderValue::from_static("application/vnd.amazon.eventstream"),
        );
        for (key, value) in &self.config.extra_headers {
            if is_reserved_provider_header(key) {
                continue;
            }
            if let (Ok(name), Ok(val)) = (
                reqwest::header::HeaderName::from_bytes(key.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                headers.insert(name, val);
            }
        }
        append_trace_context_headers(&mut headers, request.trace_context.as_ref());
        let signed = cloud_auth::sign_bedrock_request(
            &url,
            &region,
            &body_bytes,
            headers,
            credentials,
            Utc::now(),
        )
        .map_err(|error| ApiError::ProviderUnavailable {
            reason: format!("AWS Bedrock SigV4 signing failed: {error}"),
        })?;
        Ok((url, signed.headers, body_bytes))
    }

    /// 执行 Bedrock InvokeModelWithResponseStream，解码 event-stream 为 Anthropic SSE 事件。
    async fn do_stream_bedrock_request(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        body_bytes: &[u8],
        request: &ModelRequest,
        mut callback: Option<&mut crate::ModelEventCallback<'_>>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let request_start = std::time::Instant::now();
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        self.debug_log(
            "HTTP_REQUEST",
            &format!(
                "POST {} (bedrock stream) body_len={}",
                url,
                body_bytes.len()
            ),
        );
        let send_future = self
            .client
            .post(url)
            .headers(headers.clone())
            .body(body_bytes.to_vec())
            .send();
        let response = select_or_cancel(send_future, request)
            .await?
            .map_err(classify_reqwest_error)?;
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        let status = response.status();
        self.debug_log(
            "HTTP_RESPONSE",
            &format!("status={} elapsed={:?}", status, request_start.elapsed()),
        );
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let error_body = select_or_cancel(response.text(), request)
                .await?
                .unwrap_or_default();
            self.debug_log(
                "HTTP_ERROR",
                &format!(
                    "status={} body={}",
                    status,
                    &error_body[..error_body.len().min(500)]
                ),
            );
            return Err(classify_http_status(
                status.as_u16(),
                &error_body,
                retry_after.as_deref(),
            ));
        }

        let session_id = &request.session_id;
        let mut events = vec![QueryEvent::Started {
            session_id: session_id.clone(),
        }];
        let mut stream = response.bytes_stream();
        let mut binary_buf: Vec<u8> = Vec::new();
        let mut sse_buffer = String::new();
        let mut content_blocks: Vec<Option<StreamContentBlock>> = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason: Option<String> = None;

        loop {
            if request.is_cancelled() {
                return Err(ApiError::Cancelled);
            }
            let Some(chunk_result) = select_or_cancel(stream.next(), request).await? else {
                break;
            };
            let chunk = chunk_result.map_err(|e| ApiError::Http {
                reason: t_with_params(
                    "api.readBedrockStreamResponseFailed",
                    &[("error", &e.to_string())],
                ),
            })?;
            self.debug_log(
                "STREAM_CHUNK",
                &format!("bedrock chunk {} bytes", chunk.len()),
            );
            binary_buf.extend_from_slice(&chunk);

            loop {
                if binary_buf.len() < 4 {
                    break;
                }
                let total_length =
                    u32::from_be_bytes(binary_buf[0..4].try_into().unwrap_or([0; 4])) as usize;
                if total_length < 16 || binary_buf.len() < total_length {
                    break;
                }
                let frame = binary_buf[0..total_length].to_vec();
                binary_buf.drain(0..total_length);
                if let Some(frame_payload) = cloud_auth::decode_bedrock_event_stream_chunk(&frame)
                    && let Some(sse_line) =
                        cloud_auth::bedrock_stream_payload_to_sse_data_line(&frame_payload)
                {
                    sse_buffer.push_str(&sse_line);
                    sse_buffer.push('\n');
                }
            }

            while let Some(event_end) = find_sse_event_boundary(&sse_buffer) {
                let event_str = sse_buffer[..event_end].to_string();
                sse_buffer = sse_buffer[event_end..].to_string();
                for line in event_str.lines() {
                    let line = line.trim_end_matches('\r');
                    if let Some(json_str) = line.strip_prefix("data:").map(str::trim_start) {
                        if json_str.trim() == "[DONE]" {
                            continue;
                        }
                        match serde_json::from_str::<AnthropicStreamEvent>(json_str) {
                            Ok(event) => {
                                let event_count_before = events.len();
                                let stream_events = self.process_stream_event(
                                    event,
                                    &mut events,
                                    &mut content_blocks,
                                    &mut usage,
                                    &mut stop_reason,
                                    session_id,
                                );
                                if let Some(callback) = callback.as_deref_mut() {
                                    for new_event in &events[event_count_before..] {
                                        callback(&crate::ModelStreamEvent::Query(
                                            new_event.clone(),
                                        ));
                                    }
                                    for stream_event in stream_events {
                                        callback(&stream_event);
                                    }
                                }
                            }
                            Err(e) => {
                                tracing::debug!(
                                    "{}",
                                    t_with_params(
                                        "api.parseBedrockSseEventFailed",
                                        &[("error", &e.to_string()), ("json_str", json_str)]
                                    )
                                );
                            }
                        }
                    }
                }
            }
        }

        let mut content_blocks: Vec<ContentBlock> = content_blocks
            .into_iter()
            .flatten()
            .filter_map(StreamContentBlock::into_content_block)
            .collect();
        for block in &mut content_blocks {
            if let ContentBlock::Thinking {
                state: Some(state), ..
            } = block
            {
                state.scope = crate::formats::convert::reasoning_scope(
                    &self.config,
                    &request.model,
                    "anthropic",
                );
            }
        }
        if !content_blocks.is_empty() {
            events.push(QueryEvent::Message {
                message: Message::new(MessageRole::Assistant, content_blocks),
            });
        }
        events.push(QueryEvent::Usage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
        });
        events.push(QueryEvent::Finished {
            session_id: session_id.clone(),
        });
        Ok(ModelStreamResponse {
            events,
            usage,
            stop_reason,
        })
    }

    /// 执行单次流式请求。
    async fn do_stream_request(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        body: &AnthropicRequest,
        request: &ModelRequest,
        mut callback: Option<&mut crate::ModelEventCallback<'_>>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let request_start = std::time::Instant::now();
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        self.debug_log(
            "HTTP_REQUEST",
            &format!("POST {} stream={}", url, request.stream),
        );
        let send_future = self
            .client
            .post(url)
            .headers(headers.clone())
            .json(body)
            .send();
        record_outbound_audit(
            OutboundAuditEvent::new(OutboundAuditChannel::Api, "model_request", url, "attempted")
                .with_transport("https"),
        );
        let response = select_or_cancel(send_future, request)
            .await?
            .map_err(classify_reqwest_error)?;
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        let session_id = &request.session_id;

        let status = response.status();
        record_outbound_audit(
            OutboundAuditEvent::new(
                OutboundAuditChannel::Api,
                "model_response",
                url,
                if status.is_success() {
                    "success"
                } else {
                    "error"
                },
            )
            .with_transport("https")
            .with_detail(format!("http_status={}", status.as_u16())),
        );
        self.debug_log(
            "HTTP_RESPONSE",
            &format!("status={} elapsed={:?}", status, request_start.elapsed()),
        );
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let error_body = select_or_cancel(response.text(), request)
                .await?
                .unwrap_or_default();
            self.debug_log(
                "HTTP_ERROR",
                &format!(
                    "status={} body={}",
                    status,
                    &error_body[..error_body.len().min(500)]
                ),
            );
            return Err(classify_http_status(
                status.as_u16(),
                &error_body,
                retry_after.as_deref(),
            ));
        }

        if !request.stream {
            let response_body = select_or_cancel(response.text(), request)
                .await?
                .map_err(classify_reqwest_error)?;
            return parse_non_stream_response(session_id, &response_body).map(|response| {
                crate::formats::convert::bind_response_state(
                    response,
                    &crate::formats::convert::reasoning_scope(
                        &self.config,
                        &request.model,
                        "anthropic",
                    ),
                )
            });
        }

        if response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("application/json"))
        {
            let text = select_or_cancel(response.text(), request)
                .await?
                .map_err(classify_reqwest_error)?;
            return parse_non_stream_response(session_id, &text).map(|response| {
                crate::formats::convert::bind_response_state(
                    response,
                    &crate::formats::convert::reasoning_scope(
                        &self.config,
                        &request.model,
                        "anthropic",
                    ),
                )
            });
        }

        let mut events = vec![QueryEvent::Started {
            session_id: session_id.clone(),
        }];

        let mut stream = response.bytes_stream();
        let mut buffer = String::new();
        let mut utf8 = crate::streaming::Utf8StreamDecoder::default();
        let mut content_blocks: Vec<Option<StreamContentBlock>> = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason: Option<String> = None;
        // === 流空闲监视器 ===
        // 对齐 TS 流式超时行为：如果超过 IDLE_TIMEOUT_MS 未收到任何数据，
        // 则中止等待并返回超时；已有输出的请求不会重放。
        loop {
            let Some(chunk_result) =
                read_model_chunk(&mut stream, request, self.config.timeout).await?
            else {
                break;
            };
            let chunk = chunk_result.map_err(|e| ApiError::Http {
                reason: t_with_params("api.readStreamResponseFailed", &[("error", &e.to_string())]),
            })?;

            self.debug_log(
                "STREAM_CHUNK",
                &format!("anthropic chunk {} bytes", chunk.len()),
            );
            utf8.push(&chunk, &mut buffer)?;
            let finished = sse_stream_is_finished(&buffer, "message_stop");

            // 处理 SSE 事件
            while let Some(event_end) = find_sse_event_boundary(&buffer) {
                let event_str = buffer[..event_end].to_string();
                buffer = buffer[event_end..].to_string();

                for line in event_str.lines() {
                    let line = line.trim_end_matches('\r');
                    if let Some(json_str) = line.strip_prefix("data:").map(str::trim_start) {
                        if json_str.trim() == "[DONE]" {
                            continue;
                        }
                        match serde_json::from_str::<AnthropicStreamEvent>(json_str) {
                            Ok(event) => {
                                self.debug_log(
                                    "SSE_EVENT",
                                    &format!(
                                        "event_type={}",
                                        match &event {
                                            AnthropicStreamEvent::MessageStart { .. } =>
                                                "message_start",
                                            AnthropicStreamEvent::ContentBlockStart { .. } =>
                                                "content_block_start",
                                            AnthropicStreamEvent::ContentBlockDelta { .. } =>
                                                "content_block_delta",
                                            AnthropicStreamEvent::ContentBlockStop { .. } =>
                                                "content_block_stop",
                                            AnthropicStreamEvent::MessageDelta { .. } =>
                                                "message_delta",
                                            AnthropicStreamEvent::MessageStop => "message_stop",
                                            AnthropicStreamEvent::Ping => "ping",
                                            AnthropicStreamEvent::Error { .. } => "error",
                                        }
                                    ),
                                );
                                let event_count_before = events.len();
                                let stream_events = self.process_stream_event(
                                    event,
                                    &mut events,
                                    &mut content_blocks,
                                    &mut usage,
                                    &mut stop_reason,
                                    session_id,
                                );
                                if let Some(callback) = callback.as_deref_mut() {
                                    for new_event in &events[event_count_before..] {
                                        callback(&crate::ModelStreamEvent::Query(
                                            new_event.clone(),
                                        ));
                                    }
                                    for stream_event in stream_events {
                                        callback(&stream_event);
                                    }
                                }
                            }
                            Err(e) => {
                                self.debug_log(
                                    "SSE_PARSE_ERROR",
                                    &format!("{} data: {}", e, json_str),
                                );
                                // 尝试解析代理 API 的非标准错误格式
                                if let Ok(error_val) =
                                    serde_json::from_str::<serde_json::Value>(json_str)
                                {
                                    if let Some(detail) =
                                        error_val.get("detail").and_then(|v| v.as_str())
                                    {
                                        return Err(ApiError::RateLimit {
                                            reason: t_with_params(
                                                "api.proxyApiError",
                                                &[("detail", detail)],
                                            ),
                                            retry_after_seconds: None,
                                        });
                                    }
                                    if let Some(error_msg) =
                                        error_val.get("error").and_then(|v| v.as_str())
                                    {
                                        return Err(ApiError::Http {
                                            reason: t_with_params(
                                                "api.proxyApiError",
                                                &[("detail", error_msg)],
                                            ),
                                        });
                                    }
                                }
                                tracing::debug!(
                                    "{}",
                                    t_with_params(
                                        "api.parseSseEventFailed",
                                        &[("error", &e.to_string()), ("json_str", json_str)]
                                    )
                                );
                            }
                        }
                    }
                }
            }
            if finished {
                break;
            }
        }

        utf8.finish()?;

        // 处理 buffer 中剩余的数据
        if !buffer.trim().is_empty() {
            // 检测代理 API 返回的非标准错误格式（如 {"detail":"Daily limit exceeded"}）
            // 这些错误可能以 HTTP 200 返回，但 body 不是 SSE 格式
            let trimmed_buffer = buffer.trim();
            if !trimmed_buffer.contains("data: ") {
                // 整个响应都不是 SSE 格式，可能是错误 JSON
                if let Ok(error_val) = serde_json::from_str::<serde_json::Value>(trimmed_buffer) {
                    if let Some(detail) = error_val.get("detail").and_then(|v| v.as_str()) {
                        return Err(ApiError::RateLimit {
                            reason: t_with_params("api.proxyApiError", &[("detail", detail)]),
                            retry_after_seconds: None,
                        });
                    }
                    if let Some(error_msg) = error_val.get("error").and_then(|v| v.as_str()) {
                        return Err(ApiError::Http {
                            reason: t_with_params("api.proxyApiError", &[("detail", error_msg)]),
                        });
                    }
                    // 其他非标准 JSON 响应
                    return Err(ApiError::Parse {
                        reason: t_with_params(
                            "api.nonSseResponse",
                            &[("body", &trimmed_buffer[..trimmed_buffer.len().min(200)])],
                        ),
                    });
                }
            }
            for line in buffer.lines() {
                let line = line.trim_end_matches('\r');
                if let Some(json_str) = line.strip_prefix("data:").map(str::trim_start) {
                    if json_str.trim() == "[DONE]" {
                        continue;
                    }
                    if let Ok(event) = serde_json::from_str::<AnthropicStreamEvent>(json_str) {
                        let _ = self.process_stream_event(
                            event,
                            &mut events,
                            &mut content_blocks,
                            &mut usage,
                            &mut stop_reason,
                            session_id,
                        );
                    }
                }
            }
        }

        // 构造最终消息
        let mut content_blocks: Vec<ContentBlock> = content_blocks
            .into_iter()
            .flatten()
            .filter_map(StreamContentBlock::into_content_block)
            .collect();
        for block in &mut content_blocks {
            if let ContentBlock::Thinking {
                state: Some(state), ..
            } = block
            {
                state.scope = crate::formats::convert::reasoning_scope(
                    &self.config,
                    &request.model,
                    "anthropic",
                );
            }
        }

        if !content_blocks.is_empty() {
            events.push(QueryEvent::Message {
                message: Message::new(MessageRole::Assistant, content_blocks),
            });
        }

        events.push(QueryEvent::Usage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
        });
        events.push(QueryEvent::Finished {
            session_id: session_id.clone(),
        });

        Ok(ModelStreamResponse {
            events,
            usage,
            stop_reason,
        })
    }

    /// 执行 Anthropic JSON 非流式请求。
    async fn do_non_stream_anthropic_json_request(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        body: &AnthropicRequest,
        request: &ModelRequest,
    ) -> Result<ModelStreamResponse, ApiError> {
        let request_start = std::time::Instant::now();
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        self.debug_log("HTTP_REQUEST", &format!("POST {} (non-stream)", url));
        let response = select_or_cancel(
            self.client
                .post(url)
                .headers(headers.clone())
                .json(body)
                .send(),
            request,
        )
        .await?
        .map_err(classify_reqwest_error)?;
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        let status = response.status();
        self.debug_log(
            "HTTP_RESPONSE",
            &format!("status={} elapsed={:?}", status, request_start.elapsed()),
        );
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let error_body = select_or_cancel(response.text(), request)
                .await?
                .unwrap_or_default();
            self.debug_log(
                "HTTP_ERROR",
                &format!(
                    "status={} body={}",
                    status,
                    &error_body[..error_body.len().min(500)]
                ),
            );
            return Err(classify_http_status(
                status.as_u16(),
                &error_body,
                retry_after.as_deref(),
            ));
        }
        let response_body = select_or_cancel(response.text(), request)
            .await?
            .map_err(classify_reqwest_error)?;
        parse_non_stream_response(&request.session_id, &response_body).map(|response| {
            crate::formats::convert::bind_response_state(
                response,
                &crate::formats::convert::reasoning_scope(
                    &self.config,
                    &request.model,
                    "anthropic",
                ),
            )
        })
    }

    /// 执行 OpenAI-compatible 非流式请求。
    async fn do_non_stream_openai_request(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        body: &serde_json::Value,
        request: &ModelRequest,
    ) -> Result<ModelStreamResponse, ApiError> {
        let request_start = std::time::Instant::now();
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        self.debug_log("HTTP_REQUEST", &format!("POST {} (openai non-stream)", url));
        let response = select_or_cancel(
            self.client
                .post(url)
                .headers(headers.clone())
                .json(body)
                .send(),
            request,
        )
        .await?
        .map_err(classify_reqwest_error)?;
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }

        let status = response.status();
        self.debug_log(
            "HTTP_RESPONSE",
            &format!("status={} elapsed={:?}", status, request_start.elapsed()),
        );
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let error_body = select_or_cancel(response.text(), request)
                .await?
                .unwrap_or_default();
            self.debug_log(
                "HTTP_ERROR",
                &format!(
                    "status={} body={}",
                    status,
                    &error_body[..error_body.len().min(500)]
                ),
            );
            return Err(classify_http_status(
                status.as_u16(),
                &error_body,
                retry_after.as_deref(),
            ));
        }

        let response_body = select_or_cancel(response.text(), request)
            .await?
            .map_err(classify_reqwest_error)?;
        parse_openai_chat_response(&request.session_id, &response_body)
    }

    /// Streaming request with a caller callback and bounded retries for transient
    /// failures (connect errors, timeouts, 5xx/429). Shared by the
    /// OpenAI-compatible and Anthropic streaming paths.
    ///
    /// Retries are only attempted while the caller's callback has not yet
    /// received a model event. Once partial output has been delivered, a retry
    /// would replay content the caller already rendered, so the error is
    /// surfaced instead.
    async fn stream_with_callback_retries(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        target: CallbackStreamTarget<'_>,
        request: &ModelRequest,
        callback: &mut crate::ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let mut retry_events = Vec::new();
        let mut attempt: u32 = 0;
        loop {
            if request.is_cancelled() {
                return Err(ApiError::Cancelled);
            }
            if attempt > 0 {
                let retry_delay = retry_delay_for_attempt(self.config.retry_interval, attempt);
                self.debug_log(
                    "API_RETRY",
                    &format!(
                        "stream attempt {}/{} after {:?}",
                        attempt + 1,
                        self.config.max_retries,
                        retry_delay
                    ),
                );
                sleep_or_cancel(retry_delay, request).await?;
            }
            let delivered = std::sync::atomic::AtomicBool::new(false);
            let result = {
                let mut forward: crate::ModelEventCallback<'_> =
                    Box::new(|event: &crate::ModelStreamEvent| {
                        delivered.store(true, std::sync::atomic::Ordering::SeqCst);
                        callback(event);
                    });
                match target {
                    CallbackStreamTarget::OpenAi { body } => {
                        self.do_stream_openai_request(
                            url,
                            headers,
                            body,
                            request,
                            Some(&mut forward),
                        )
                        .await
                    }
                    CallbackStreamTarget::Anthropic { body } => {
                        self.do_stream_request(url, headers, body, request, Some(&mut forward))
                            .await
                    }
                }
            };
            match result {
                Ok(response) => return Ok(Self::attach_retry_events(response, retry_events)),
                Err(error) => {
                    let partial_output_delivered =
                        delivered.load(std::sync::atomic::Ordering::SeqCst);
                    if partial_output_delivered
                        || !error.is_retryable()
                        || attempt >= self.config.max_retries
                    {
                        return Err(error);
                    }
                    attempt += 1;
                    let next_delay = retry_delay_for_attempt(self.config.retry_interval, attempt);
                    tracing::warn!(
                        "stream request failed, retrying {}/{} in {:?}: {}",
                        attempt,
                        self.config.max_retries,
                        next_delay,
                        error
                    );
                    let retry_event = QueryEvent::Transition {
                        reason: format!(
                            "api_retry: provider={} retry={}/{} wait_ms={} error={}",
                            self.config.provider_name,
                            attempt,
                            self.config.max_retries,
                            next_delay.as_millis(),
                            error
                        ),
                        attempt: Some(attempt),
                    };
                    // Deliver diagnostics before backoff, even if every attempt fails.
                    // This bypasses `forward`: a retry notice is not partial model output.
                    callback(&crate::ModelStreamEvent::Query(retry_event.clone()));
                    retry_events.push(retry_event);
                }
            }
        }
    }

    async fn do_stream_openai_request(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        body: &serde_json::Value,
        request: &ModelRequest,
        mut callback: Option<&mut crate::ModelEventCallback<'_>>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let request_start = std::time::Instant::now();
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        self.debug_log("HTTP_REQUEST", &format!("POST {} (openai stream)", url));
        let response = select_or_cancel(
            self.client
                .post(url)
                .headers(headers.clone())
                .json(body)
                .send(),
            request,
        )
        .await?
        .map_err(classify_reqwest_error)?;
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }

        let status = response.status();
        self.debug_log(
            "HTTP_RESPONSE",
            &format!("status={} elapsed={:?}", status, request_start.elapsed()),
        );
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let error_body = select_or_cancel(response.text(), request)
                .await?
                .unwrap_or_default();
            self.debug_log(
                "HTTP_ERROR",
                &format!(
                    "status={} body={}",
                    status,
                    &error_body[..error_body.len().min(500)]
                ),
            );
            return Err(classify_http_status(
                status.as_u16(),
                &error_body,
                retry_after.as_deref(),
            ));
        }

        if response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("application/json"))
        {
            let text = select_or_cancel(response.text(), request)
                .await?
                .map_err(classify_reqwest_error)?;
            return parse_openai_chat_response(&request.session_id, &text);
        }

        let mut events = vec![QueryEvent::Started {
            session_id: request.session_id.clone(),
        }];
        let mut stream = response.bytes_stream();
        let mut buffer = String::new();
        let mut utf8 = crate::streaming::Utf8StreamDecoder::default();
        let mut accumulator = OpenAiStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason: Option<String> = None;

        // === Stream Idle Watchdog ===
        // 与其他协议共用读超时，避免没有数据时无限等待。
        // 已有输出的请求不会因超时而重复生成。
        loop {
            let Some(chunk_result) =
                read_model_chunk(&mut stream, request, self.config.timeout).await?
            else {
                break;
            };
            let chunk = chunk_result.map_err(|e| ApiError::Http {
                reason: t_with_params(
                    "api.readOpenaiCompatibleStreamResponseFailed",
                    &[("error", &e.to_string())],
                ),
            })?;

            self.debug_log(
                "STREAM_CHUNK",
                &format!("openai chunk {} bytes", chunk.len()),
            );
            utf8.push(&chunk, &mut buffer)?;
            let finished = sse_stream_is_finished(&buffer, "[DONE]");
            process_openai_sse_buffer_with_callback(
                &mut buffer,
                false,
                &mut events,
                &mut accumulator,
                &mut usage,
                &mut stop_reason,
                callback.as_deref_mut(),
            );
            if finished {
                break;
            }
        }

        utf8.finish()?;

        process_openai_sse_buffer_with_callback(
            &mut buffer,
            true,
            &mut events,
            &mut accumulator,
            &mut usage,
            &mut stop_reason,
            callback.as_deref_mut(),
        );

        let mut content_blocks = accumulator.into_content_blocks()?;
        for block in &mut content_blocks {
            if let ContentBlock::Thinking {
                state: Some(state), ..
            } = block
            {
                state.scope = crate::formats::convert::reasoning_scope(
                    &self.config,
                    &request.model,
                    "openai_responses",
                );
            }
        }
        if !content_blocks.is_empty() {
            events.push(QueryEvent::Message {
                message: Message::new(MessageRole::Assistant, content_blocks),
            });
        }
        events.push(QueryEvent::Usage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
        });
        events.push(QueryEvent::Finished {
            session_id: request.session_id.clone(),
        });

        Ok(ModelStreamResponse {
            events,
            usage,
            stop_reason,
        })
    }

    /// 执行 OpenAI Responses API 非流式请求。
    async fn do_non_stream_responses_request(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        body: &serde_json::Value,
        request: &ModelRequest,
    ) -> Result<ModelStreamResponse, ApiError> {
        let request_start = std::time::Instant::now();
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        self.debug_log(
            "HTTP_REQUEST",
            &format!("POST {} (responses non-stream)", url),
        );
        let response = select_or_cancel(
            self.client
                .post(url)
                .headers(headers.clone())
                .json(body)
                .send(),
            request,
        )
        .await?
        .map_err(classify_reqwest_error)?;
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }

        let status = response.status();
        self.debug_log(
            "HTTP_RESPONSE",
            &format!("status={} elapsed={:?}", status, request_start.elapsed()),
        );
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let error_body = select_or_cancel(response.text(), request)
                .await?
                .unwrap_or_default();
            self.debug_log(
                "HTTP_ERROR",
                &format!(
                    "status={} body={}",
                    status,
                    &error_body[..error_body.len().min(500)]
                ),
            );
            return Err(classify_http_status(
                status.as_u16(),
                &error_body,
                retry_after.as_deref(),
            ));
        }

        let response_body = select_or_cancel(response.text(), request)
            .await?
            .map_err(classify_reqwest_error)?;
        crate::formats::responses::parse_non_stream_response(&request.session_id, &response_body)
            .map(|response| {
                crate::formats::convert::bind_response_state(
                    response,
                    &crate::formats::convert::reasoning_scope(
                        &self.config,
                        &request.model,
                        "openai_responses",
                    ),
                )
            })
    }

    /// 执行 OpenAI Responses API 流式请求。
    async fn do_stream_responses_request(
        &self,
        url: &str,
        headers: &reqwest::header::HeaderMap,
        body: &serde_json::Value,
        request: &ModelRequest,
        mut callback: Option<&mut crate::ModelEventCallback<'_>>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let request_start = std::time::Instant::now();
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }
        self.debug_log("HTTP_REQUEST", &format!("POST {} (responses stream)", url));
        let response = select_or_cancel(
            self.client
                .post(url)
                .headers(headers.clone())
                .json(body)
                .send(),
            request,
        )
        .await?
        .map_err(classify_reqwest_error)?;
        if request.is_cancelled() {
            return Err(ApiError::Cancelled);
        }

        let status = response.status();
        self.debug_log(
            "HTTP_RESPONSE",
            &format!("status={} elapsed={:?}", status, request_start.elapsed()),
        );
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string());
            let error_body = select_or_cancel(response.text(), request)
                .await?
                .unwrap_or_default();
            self.debug_log(
                "HTTP_ERROR",
                &format!(
                    "status={} body={}",
                    status,
                    &error_body[..error_body.len().min(500)]
                ),
            );
            return Err(classify_http_status(
                status.as_u16(),
                &error_body,
                retry_after.as_deref(),
            ));
        }

        if response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("application/json"))
        {
            let text = select_or_cancel(response.text(), request)
                .await?
                .map_err(classify_reqwest_error)?;
            return crate::formats::responses::parse_non_stream_response(
                &request.session_id,
                &text,
            )
            .map(|response| {
                crate::formats::convert::bind_response_state(
                    response,
                    &crate::formats::convert::reasoning_scope(
                        &self.config,
                        &request.model,
                        "openai_responses",
                    ),
                )
            });
        }

        let mut events = vec![QueryEvent::Started {
            session_id: request.session_id.clone(),
        }];
        let mut stream = response.bytes_stream();
        let mut buffer = String::new();
        let mut utf8 = crate::streaming::Utf8StreamDecoder::default();
        let mut accumulator = crate::formats::responses::ResponsesStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason: Option<String> = None;

        // === Stream Idle Watchdog ===
        // 与 Anthropic/OpenAI-chat 一致的 idle 超时，避免 responses 流挂起。
        loop {
            let Some(chunk_result) =
                read_model_chunk(&mut stream, request, self.config.timeout).await?
            else {
                break;
            };
            let chunk = chunk_result.map_err(|e| ApiError::Http {
                reason: t_with_params(
                    "api.readOpenaiCompatibleStreamResponseFailed",
                    &[("error", &e.to_string())],
                ),
            })?;
            self.debug_log(
                "STREAM_CHUNK",
                &format!("responses chunk {} bytes", chunk.len()),
            );
            utf8.push(&chunk, &mut buffer)?;
            let finished = [
                "response.completed",
                "response.incomplete",
                "response.failed",
            ]
            .iter()
            .any(|terminal| sse_stream_is_finished(&buffer, terminal));
            crate::formats::responses::process_sse_buffer_with_callback(
                &mut buffer,
                false,
                &mut events,
                &mut accumulator,
                &mut usage,
                &mut stop_reason,
                callback.as_deref_mut(),
            );
            if finished {
                break;
            }
        }

        utf8.finish()?;

        crate::formats::responses::process_sse_buffer_with_callback(
            &mut buffer,
            true,
            &mut events,
            &mut accumulator,
            &mut usage,
            &mut stop_reason,
            callback.as_deref_mut(),
        );

        if let Some(reason) = accumulator.failure() {
            return Err(ApiError::Http {
                reason: format!("OpenAI Responses API stream failed: {reason}"),
            });
        }

        let mut content_blocks = accumulator.into_content_blocks()?;
        for block in &mut content_blocks {
            if let ContentBlock::Thinking {
                state: Some(state), ..
            } = block
            {
                state.scope = crate::formats::convert::reasoning_scope(
                    &self.config,
                    &request.model,
                    "openai_responses",
                );
            }
        }
        if !content_blocks.is_empty() {
            events.push(QueryEvent::Message {
                message: Message::new(MessageRole::Assistant, content_blocks),
            });
        }
        events.push(QueryEvent::Usage {
            input_tokens: usage.input_tokens,
            output_tokens: usage.output_tokens,
        });
        events.push(QueryEvent::Finished {
            session_id: request.session_id.clone(),
        });

        Ok(ModelStreamResponse {
            events,
            usage,
            stop_reason,
        })
    }

    /// 处理单个流式事件。
    #[allow(clippy::too_many_arguments)]
    fn process_stream_event(
        &self,
        event: AnthropicStreamEvent,
        events: &mut Vec<QueryEvent>,
        content_blocks: &mut Vec<Option<StreamContentBlock>>,
        usage: &mut Usage,
        stop_reason: &mut Option<String>,
        _session_id: &SessionId,
    ) -> Vec<crate::ModelStreamEvent> {
        let mut stream_events = Vec::new();
        match event {
            AnthropicStreamEvent::MessageStart { message } => {
                if let Some(stream_usage) = message.usage {
                    merge_stream_usage(usage, &stream_usage);
                }
            }
            AnthropicStreamEvent::ContentBlockStart {
                index,
                content_block,
            } => match content_block {
                AnthropicContentBlock::ToolUse { id, name, input } => {
                    ensure_stream_block_slot(content_blocks, index);
                    if name.trim().is_empty() {
                        eprintln!(
                            "[api] ignoring Anthropic tool_use with empty name (id={})",
                            id
                        );
                    } else {
                        stream_events.push(crate::ModelStreamEvent::ToolCallStarted {
                            index,
                            id: id.clone(),
                            name: name.clone(),
                        });
                        content_blocks[index] = Some(StreamContentBlock::ToolUse {
                            id,
                            name,
                            input_json: String::new(),
                            initial_input_json: input.to_string(),
                        });
                    }
                }
                AnthropicContentBlock::Thinking {
                    thinking,
                    signature,
                } => {
                    ensure_stream_block_slot(content_blocks, index);
                    content_blocks[index] = Some(StreamContentBlock::Thinking {
                        thinking: thinking.clone(),
                        state: Some(poem_protocol::ProviderReasoningState {
                            format: "anthropic".into(),
                            scope: crate::formats::convert::reasoning_scope(
                                &self.config,
                                &self.config.model,
                                "anthropic",
                            ),
                            value: serde_json::json!({"type":"thinking", "thinking":thinking, "signature":signature}),
                        }),
                    });
                    if !thinking.is_empty() {
                        events.push(QueryEvent::ThinkingDelta { thinking });
                    }
                }
                AnthropicContentBlock::RedactedThinking { data } => {
                    ensure_stream_block_slot(content_blocks, index);
                    content_blocks[index] = Some(StreamContentBlock::Thinking {
                        thinking: String::new(),
                        state: Some(poem_protocol::ProviderReasoningState {
                            format: "anthropic".into(),
                            scope: crate::formats::convert::reasoning_scope(
                                &self.config,
                                &self.config.model,
                                "anthropic",
                            ),
                            value: serde_json::json!({"type":"redacted_thinking", "data":data}),
                        }),
                    });
                }
                AnthropicContentBlock::Text { .. } => {
                    ensure_stream_block_slot(content_blocks, index);
                    content_blocks[index] = Some(StreamContentBlock::Text {
                        text: String::new(),
                    });
                }
            },
            AnthropicStreamEvent::ContentBlockDelta { index, delta } => {
                self.debug_log(
                    "CONTENT_BLOCK_DELTA",
                    &format!(
                        "index={} delta_type={}",
                        index,
                        match &delta {
                            AnthropicDelta::TextDelta { .. } => "text",
                            AnthropicDelta::InputJsonDelta { .. } => "input_json",
                            AnthropicDelta::ThinkingDelta { .. } => "thinking",
                            AnthropicDelta::SignatureDelta { .. } => "signature",
                        }
                    ),
                );
                match delta {
                    AnthropicDelta::SignatureDelta { signature } => {
                        if let Some(Some(StreamContentBlock::Thinking {
                            state: Some(state), ..
                        })) = content_blocks.get_mut(index)
                        {
                            let existing = state.value["signature"].as_str().unwrap_or("");
                            state.value["signature"] =
                                serde_json::json!(format!("{existing}{signature}"));
                        }
                    }
                    AnthropicDelta::TextDelta { text } => {
                        ensure_stream_block_slot(content_blocks, index);
                        match content_blocks[index].as_mut() {
                            Some(StreamContentBlock::Text { text: existing }) => {
                                existing.push_str(&text);
                            }
                            None => {
                                content_blocks[index] =
                                    Some(StreamContentBlock::Text { text: text.clone() });
                            }
                            _ => {}
                        }
                        events.push(QueryEvent::AssistantDelta { text });
                    }
                    AnthropicDelta::InputJsonDelta { partial_json } => {
                        ensure_stream_block_slot(content_blocks, index);
                        if let Some(StreamContentBlock::ToolUse { input_json, .. }) =
                            content_blocks[index].as_mut()
                        {
                            input_json.push_str(&partial_json);
                            stream_events.push(crate::ModelStreamEvent::ToolCallInputDelta {
                                index,
                                partial_json,
                            });
                        }
                    }
                    AnthropicDelta::ThinkingDelta { thinking } => {
                        ensure_stream_block_slot(content_blocks, index);
                        match content_blocks[index].as_mut() {
                            Some(StreamContentBlock::Thinking {
                                thinking: existing, ..
                            }) => {
                                existing.push_str(&thinking);
                            }
                            None => {
                                content_blocks[index] = Some(StreamContentBlock::Thinking {
                                    thinking: thinking.clone(),
                                    state: None,
                                });
                            }
                            _ => {}
                        }
                        events.push(QueryEvent::ThinkingDelta { thinking });
                    }
                }
            }
            AnthropicStreamEvent::ContentBlockStop { index } => {
                if index >= content_blocks.len() || content_blocks[index].is_none() {
                    tracing::debug!(
                        "{}",
                        t_with_params(
                            "api.uninitializedContentBlockStop",
                            &[("index", &index.to_string())]
                        )
                    );
                } else if let Some(StreamContentBlock::ToolUse {
                    id,
                    name,
                    input_json,
                    initial_input_json,
                }) = content_blocks[index].as_ref()
                {
                    let final_input_json = if input_json.is_empty() {
                        initial_input_json
                    } else {
                        input_json
                    };
                    match validated_stream_tool_use(index, id, name, final_input_json) {
                        Ok(tool_use) => {
                            stream_events.push(crate::ModelStreamEvent::ToolCallFinished {
                                index,
                                tool_use,
                            });
                        }
                        Err(message) => {
                            content_blocks[index] = None;
                            events.push(QueryEvent::Error {
                                error_type: "invalid_tool_call_stream".to_string(),
                                message,
                            });
                        }
                    }
                }
            }
            AnthropicStreamEvent::MessageDelta {
                delta,
                usage: delta_usage,
            } => {
                self.debug_log(
                    "MESSAGE_DELTA",
                    &format!(
                        "stop_reason={:?} usage={:?}",
                        delta.stop_reason, delta_usage
                    ),
                );
                if let Some(reason) = delta.stop_reason {
                    *stop_reason = Some(reason);
                }
                if let Some(stream_usage) = delta_usage {
                    merge_stream_usage(usage, &stream_usage);
                }
            }
            AnthropicStreamEvent::MessageStop => {}
            AnthropicStreamEvent::Ping => {}
            AnthropicStreamEvent::Error { error } => {
                events.push(QueryEvent::Error {
                    error_type: error.error_type,
                    message: error.message,
                });
            }
        }
        stream_events
    }
}

fn validated_stream_tool_use(
    index: usize,
    id: &str,
    name: &str,
    input_json: &str,
) -> Result<ToolUse, String> {
    let input = serde_json::from_str::<serde_json::Value>(input_json).map_err(|error| {
        format!("stream tool_call[{index}] arguments are not valid JSON: {error}")
    })?;
    if !input.is_object() {
        return Err(format!(
            "stream tool_call[{index}] arguments must be a JSON object"
        ));
    }
    let id = ToolUseId::new(id).map_err(|error| {
        format!("stream tool_call[{index}] has an invalid tool use ID: {error}")
    })?;
    ToolUse::new(id, name, input_json)
        .map_err(|error| format!("stream tool_call[{index}] is invalid: {error}"))
}

/// 构造结构化输出配置。
fn request_output_config(request: &ModelRequest) -> Option<serde_json::Value> {
    let format = request.output_format_json.as_deref()?;
    let format = serde_json::from_str::<serde_json::Value>(format).ok()?;
    Some(serde_json::json!({ "format": format }))
}

/// 构造 effort JSON 值。
fn model_effort_json_value(effort: &ModelEffort) -> serde_json::Value {
    match effort {
        ModelEffort::Level(level) => serde_json::Value::String(level.clone()),
        ModelEffort::Numeric(value) => serde_json::Value::Number((*value).into()),
    }
}

/// 构造请求元数据。
fn request_metadata(request: &ModelRequest) -> Option<serde_json::Value> {
    if request.query_source.is_none()
        && !request.is_non_interactive_session
        && !request.has_append_system_prompt
        && request.mcp_tools.is_empty()
    {
        return None;
    }
    Some(serde_json::json!({
        "query_source": request.query_source,
        "is_non_interactive": request.is_non_interactive_session,
        "has_append_system_prompt": request.has_append_system_prompt,
        "mcp_tools": request.mcp_tools,
    }))
}

/// 根据结构化输出请求追加 beta 头。
fn append_structured_output_beta_header(
    headers: &mut reqwest::header::HeaderMap,
    request: &ModelRequest,
) {
    let header_name = reqwest::header::HeaderName::from_static("poemai-beta");
    let existing = headers
        .get(&header_name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let mut betas: Vec<String> = existing
        .split(',')
        .map(str::trim)
        .filter(|beta| !beta.is_empty())
        .map(str::to_string)
        .collect();
    if request.output_format_json.is_some()
        && !betas
            .iter()
            .any(|beta| beta == STRUCTURED_OUTPUTS_BETA_HEADER)
    {
        betas.push(STRUCTURED_OUTPUTS_BETA_HEADER.to_string());
    }
    if crate::fast_mode::should_send_beta_header(&request.session_id, request.fast_mode)
        && !betas.iter().any(|beta| beta == FAST_MODE_BETA_HEADER)
    {
        betas.push(FAST_MODE_BETA_HEADER.to_string());
    }
    if betas.is_empty() {
        return;
    }
    if let Ok(value) = reqwest::header::HeaderValue::from_str(&betas.join(",")) {
        headers.insert(header_name, value);
    }
}

/// 解析 Anthropic 非流式消息响应。
fn parse_non_stream_response(
    session_id: &SessionId,
    body: &str,
) -> Result<ModelStreamResponse, ApiError> {
    let response =
        serde_json::from_str::<AnthropicResponse>(body).map_err(|e| ApiError::Parse {
            reason: t_with_params(
                "api.parseNonStreamResponseFailed",
                &[("error", &e.to_string())],
            ),
        })?;
    let mut usage = Usage::default();
    if let Some(response_usage) = &response.usage {
        merge_stream_usage(&mut usage, response_usage);
    }

    let content_blocks = response
        .content
        .into_iter()
        .filter_map(anthropic_content_block_to_protocol)
        .collect::<Vec<_>>();
    let mut events = vec![QueryEvent::Started {
        session_id: session_id.clone(),
    }];
    if !content_blocks.is_empty() {
        events.push(QueryEvent::Message {
            message: Message::new(MessageRole::Assistant, content_blocks),
        });
    }
    events.push(QueryEvent::Usage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
    });
    events.push(QueryEvent::Finished {
        session_id: session_id.clone(),
    });

    Ok(ModelStreamResponse {
        events,
        usage,
        stop_reason: response.stop_reason,
    })
}

/// 解析 OpenAI chat completions 非流式响应。
fn parse_openai_chat_response(
    session_id: &SessionId,
    body: &str,
) -> Result<ModelStreamResponse, ApiError> {
    let response =
        serde_json::from_str::<OpenAiChatResponse>(body).map_err(|e| ApiError::Parse {
            reason: t_with_params(
                "api.parseOpenaiCompatibleResponseFailed",
                &[("error", &e.to_string())],
            ),
        })?;
    let choice = response
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| ApiError::Parse {
            reason: t("api.openaiCompatibleMissingChoices"),
        })?;
    let message = choice.message.unwrap_or(OpenAiMessage {
        content: None,
        tool_calls: None,
    });

    let mut content_blocks = Vec::new();
    if let Some(content) = message.content {
        let text = normalize_openai_response_text(&content);
        if !text.is_empty() {
            content_blocks.push(ContentBlock::Text { text });
        }
    }
    if let Some(tool_calls) = message.tool_calls {
        for (index, tool_call) in tool_calls.into_iter().enumerate() {
            let (id, name, input_json) = parse_openai_tool_call(
                index,
                &tool_call.id,
                tool_call.function.name.as_deref(),
                tool_call.function.arguments.as_deref(),
            )?;
            content_blocks.push(ContentBlock::ToolUse {
                id,
                name,
                input_json,
            });
        }
    }

    let mut usage = Usage::default();
    if let Some(openai_usage) = response.usage {
        usage.input_tokens = openai_usage.prompt_tokens.unwrap_or_default();
        usage.output_tokens = openai_usage.completion_tokens.unwrap_or_default();
    }

    let mut events = vec![QueryEvent::Started {
        session_id: session_id.clone(),
    }];
    if !content_blocks.is_empty() {
        events.push(QueryEvent::Message {
            message: Message::new(MessageRole::Assistant, content_blocks),
        });
    }
    events.push(QueryEvent::Usage {
        input_tokens: usage.input_tokens,
        output_tokens: usage.output_tokens,
    });
    events.push(QueryEvent::Finished {
        session_id: session_id.clone(),
    });

    Ok(ModelStreamResponse {
        events,
        usage,
        stop_reason: choice.finish_reason.map(openai_finish_reason_to_protocol),
    })
}

impl OpenAiStreamAccumulator {
    fn apply_chunk(
        &mut self,
        chunk: OpenAiChatStreamChunk,
        events: &mut Vec<QueryEvent>,
        usage: &mut Usage,
        stop_reason: &mut Option<String>,
    ) {
        if let Some(openai_usage) = chunk.usage {
            usage.input_tokens = openai_usage.prompt_tokens.unwrap_or(usage.input_tokens);
            usage.output_tokens = openai_usage
                .completion_tokens
                .unwrap_or(usage.output_tokens);
        }
        for choice in chunk.choices {
            let finish_reason = choice.finish_reason;
            if let Some(reason) = finish_reason.as_ref() {
                *stop_reason = Some(openai_finish_reason_to_protocol(reason.clone()));
            }
            if let Some(delta) = choice.delta {
                if let Some(content) = delta.content {
                    let text = normalize_openai_response_text(&content);
                    if !text.is_empty() {
                        self.text.push_str(&text);
                        events.push(QueryEvent::AssistantDelta { text });
                    }
                }
                if let Some(tool_calls) = delta.tool_calls {
                    for tool_call in tool_calls {
                        self.apply_tool_call_delta(tool_call);
                    }
                }
            }
            if finish_reason.is_some() {
                self.finish_tool_calls();
            }
        }
    }

    fn apply_tool_call_delta(&mut self, tool_call: OpenAiStreamToolCall) {
        let index = tool_call.index.unwrap_or(self.tool_calls.len());
        while self.tool_calls.len() <= index {
            self.tool_calls.push(OpenAiStreamToolCallState::default());
        }
        let state = &mut self.tool_calls[index];
        if let Some(id) = tool_call.id {
            state.id = Some(id);
        }
        if let Some(function) = tool_call.function {
            if let Some(name) = function.name
                && !name.trim().is_empty()
            {
                state.name = Some(name);
            }
            if let Some(arguments) = function.arguments {
                state.arguments_received = true;
                state.arguments.push_str(&arguments);
                if state.started_emitted {
                    self.stream_events
                        .push(crate::ModelStreamEvent::ToolCallInputDelta {
                            index,
                            partial_json: arguments,
                        });
                    state.arguments_emitted = true;
                }
            }
        }
        // Some OpenAI-compatible gateways (including GLM-compatible proxies)
        // send an empty tool-call id. Preserve one generated id for the whole
        // stream so tool events and the final canonical message use the same id.
        if state.id.as_deref().is_none_or(|id| id.trim().is_empty()) && state.name.is_some() {
            state.id = Some(compat_tool_call_id(index));
        }
        if !state.started_emitted
            && let (Some(id), Some(name)) = (state.id.as_ref(), state.name.as_ref())
        {
            self.stream_events
                .push(crate::ModelStreamEvent::ToolCallStarted {
                    index,
                    id: id.clone(),
                    name: name.clone(),
                });
            state.started_emitted = true;
            if !state.arguments.is_empty() && !state.arguments_emitted {
                self.stream_events
                    .push(crate::ModelStreamEvent::ToolCallInputDelta {
                        index,
                        partial_json: state.arguments.clone(),
                    });
                state.arguments_emitted = true;
            }
        }
    }

    fn finish_tool_calls(&mut self) {
        for (index, state) in self.tool_calls.iter_mut().enumerate() {
            if state.finished_emitted {
                continue;
            }
            if state.id.as_deref().is_none_or(|id| id.trim().is_empty()) && state.name.is_some() {
                state.id = Some(compat_tool_call_id(index));
            }
            let Some(raw_id) = state.id.as_deref() else {
                continue;
            };
            let Ok((id, name, input_json)) = parse_openai_tool_call(
                index,
                raw_id,
                state.name.as_deref(),
                state.arguments_received.then_some(state.arguments.as_str()),
            ) else {
                continue;
            };
            let Ok(tool_use) = ToolUse::new(id, name, input_json) else {
                continue;
            };
            self.stream_events
                .push(crate::ModelStreamEvent::ToolCallFinished { index, tool_use });
            state.finished_emitted = true;
        }
    }

    fn drain_stream_events(&mut self) -> Vec<crate::ModelStreamEvent> {
        std::mem::take(&mut self.stream_events)
    }

    fn into_content_blocks(self) -> Result<Vec<ContentBlock>, ApiError> {
        let mut blocks = Vec::new();
        if !self.text.is_empty() {
            blocks.push(ContentBlock::Text { text: self.text });
        }
        for (index, tool_call) in self.tool_calls.into_iter().enumerate() {
            let raw_id = tool_call.id.as_deref().unwrap_or_else(|| "");
            let (id, name, input_json) = parse_openai_tool_call(
                index,
                raw_id,
                tool_call.name.as_deref(),
                tool_call
                    .arguments_received
                    .then_some(tool_call.arguments.as_str()),
            )?;
            blocks.push(ContentBlock::ToolUse {
                id,
                name,
                input_json,
            });
        }
        Ok(blocks)
    }
}

fn parse_openai_tool_call(
    index: usize,
    raw_id: &str,
    raw_name: Option<&str>,
    raw_arguments: Option<&str>,
) -> Result<(ToolUseId, String, String), ApiError> {
    let normalized_id = if raw_id.trim().is_empty() {
        compat_tool_call_id(index)
    } else {
        raw_id.trim().to_string()
    };
    let id = ToolUseId::new(normalized_id).map_err(|error| ApiError::Parse {
        reason: t_with_params(
            "api.openaiToolCallInvalidId",
            &[("index", &index.to_string()), ("error", &error.to_string())],
        ),
    })?;
    let name = normalize_returned_openai_tool_name(raw_name).ok_or_else(|| ApiError::Parse {
        reason: t_with_params(
            "api.openaiToolCallMissingFunctionName",
            &[("index", &index.to_string())],
        ),
    })?;
    let input_json = raw_arguments.ok_or_else(|| ApiError::Parse {
        reason: format!("OpenAI-compatible tool_call[{index}] is missing function arguments"),
    })?;
    // Some compatible gateways encode a no-argument call as an empty string.
    // Normalize only explicitly supplied empty arguments; missing or malformed
    // arguments still fail, and required fields are checked by the tool schema.
    let input_json = if input_json.trim().is_empty() {
        "{}"
    } else {
        input_json
    };
    let parsed =
        serde_json::from_str::<serde_json::Value>(input_json).map_err(|error| ApiError::Parse {
            reason: t_with_params(
                "api.openaiToolCallArgumentsNotJson",
                &[("index", &index.to_string()), ("error", &error.to_string())],
            ),
        })?;
    if !parsed.is_object() {
        return Err(ApiError::Parse {
            reason: t_with_params(
                "api.openaiToolCallArgumentsMustBeJsonObject",
                &[("index", &index.to_string())],
            ),
        });
    }
    Ok((id, name, input_json.to_string()))
}

/// Compatibility fallback for gateways that violate the Chat Completions
/// contract by returning `tool_calls[].id: ""`. The generated value is only
/// used at the provider boundary and is then persisted as the canonical ID.
fn compat_tool_call_id(index: usize) -> String {
    format!(
        "call_poem_{index}_{}",
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    )
}

fn process_openai_sse_buffer_with_callback(
    buffer: &mut String,
    flush_remainder: bool,
    events: &mut Vec<QueryEvent>,
    accumulator: &mut OpenAiStreamAccumulator,
    usage: &mut Usage,
    stop_reason: &mut Option<String>,
    mut callback: Option<&mut crate::ModelEventCallback<'_>>,
) {
    let before = events.len();
    process_openai_sse_buffer(
        buffer,
        flush_remainder,
        events,
        accumulator,
        usage,
        stop_reason,
    );
    if let Some(callback) = callback.as_deref_mut() {
        for event in &events[before..] {
            callback(&crate::ModelStreamEvent::Query(event.clone()));
        }
        for event in accumulator.drain_stream_events() {
            callback(&event);
        }
    } else {
        let _ = accumulator.drain_stream_events();
    }
}

fn process_openai_sse_buffer(
    buffer: &mut String,
    flush_remainder: bool,
    events: &mut Vec<QueryEvent>,
    accumulator: &mut OpenAiStreamAccumulator,
    usage: &mut Usage,
    stop_reason: &mut Option<String>,
) {
    while let Some(event_end) = find_sse_event_boundary(buffer) {
        let event_str = buffer[..event_end].to_string();
        *buffer = buffer[event_end..].to_string();
        process_openai_sse_event(&event_str, events, accumulator, usage, stop_reason);
    }
    if flush_remainder && !buffer.trim().is_empty() {
        let event_str = std::mem::take(buffer);
        process_openai_sse_event(&event_str, events, accumulator, usage, stop_reason);
    }
}

fn process_openai_sse_event(
    event_str: &str,
    events: &mut Vec<QueryEvent>,
    accumulator: &mut OpenAiStreamAccumulator,
    usage: &mut Usage,
    stop_reason: &mut Option<String>,
) {
    for line in event_str.lines() {
        let line = line.trim_end_matches('\r');
        let Some(json_str) = line
            .strip_prefix("data: ")
            .or_else(|| line.strip_prefix("data:"))
        else {
            continue;
        };
        let json_str = json_str.trim();
        if json_str.is_empty() {
            continue;
        }
        if json_str == "[DONE]" {
            accumulator.finish_tool_calls();
            continue;
        }
        match serde_json::from_str::<OpenAiChatStreamChunk>(json_str) {
            Ok(chunk) => accumulator.apply_chunk(chunk, events, usage, stop_reason),
            Err(error) => {
                if std::env::var_os("POEM_TUI_MODE").is_none() {
                    eprintln!(
                        "{}",
                        t_with_params(
                            "api.openaiSseParseFailed",
                            &[("error", &error.to_string()), ("json_str", json_str)]
                        )
                    );
                }
                tracing::debug!(
                    "{}",
                    t_with_params(
                        "api.parseOpenaiCompatibleSseEventFailed",
                        &[("error", &error.to_string()), ("json_str", json_str)]
                    )
                )
            }
        }
    }
}

fn openai_finish_reason_to_protocol(reason: String) -> String {
    if reason == "tool_calls" {
        "tool_use".to_string()
    } else {
        reason
    }
}

/// 归一化 OpenAI 响应 content 字段为文本。
fn normalize_openai_response_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(text) => text.clone(),
        serde_json::Value::Array(values) => values
            .iter()
            .map(|value| match value {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Object(object) => object
                    .get("text")
                    .and_then(|value| value.as_str())
                    .map(str::to_string)
                    .unwrap_or_else(|| value.to_string()),
                _ => value.to_string(),
            })
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        serde_json::Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// 解析 Anthropic 非流式响应中的原始 content 块 JSON。
///
/// 用于 WebSearch 等服务端工具子查询，需要读取 `web_search_tool_result` 等协议块。
pub fn parse_anthropic_response_content_blocks(
    body: &str,
) -> Result<Vec<serde_json::Value>, ApiError> {
    #[derive(Deserialize)]
    struct AnthropicResponseContentOnly {
        content: Vec<serde_json::Value>,
    }
    let response = serde_json::from_str::<AnthropicResponseContentOnly>(body).map_err(|e| {
        ApiError::Parse {
            reason: t_with_params(
                "api.parseAnthropicResponseContentFailed",
                &[("error", &e.to_string())],
            ),
        }
    })?;
    Ok(response.content)
}

/// 转换非流式 Anthropic content block。
fn anthropic_content_block_to_protocol(block: AnthropicContentBlock) -> Option<ContentBlock> {
    match block {
        AnthropicContentBlock::Text { text } => {
            if text.is_empty() {
                None
            } else {
                Some(ContentBlock::Text { text })
            }
        }
        AnthropicContentBlock::ToolUse { id, name, input } => {
            if name.trim().is_empty() {
                eprintln!(
                    "[api] ignoring Anthropic tool_use with empty name (id={})",
                    id
                );
                None
            } else {
                ToolUseId::new(id).ok().map(|id| ContentBlock::ToolUse {
                    id,
                    name,
                    input_json: input.to_string(),
                })
            }
        }
        AnthropicContentBlock::Thinking {
            thinking,
            signature,
        } => {
            let state = (!signature.is_empty()).then(|| poem_protocol::ProviderReasoningState { format:"anthropic".into(), scope:String::new(), value:serde_json::json!({"type":"thinking", "thinking":thinking, "signature":signature}) });
            if thinking.is_empty() && state.is_none() {
                None
            } else {
                Some(ContentBlock::Thinking { thinking, state })
            }
        }
        AnthropicContentBlock::RedactedThinking { data } => Some(ContentBlock::Thinking {
            thinking: String::new(),
            state: Some(poem_protocol::ProviderReasoningState {
                format: "anthropic".into(),
                scope: String::new(),
                value: serde_json::json!({"type":"redacted_thinking", "data":data}),
            }),
        }),
    }
}

/// 构造结构化 tool_result.content 数组。
///
/// `blocks` 是协议层工具结果内容块；返回值对齐 TS/Anthropic API 的 content block JSON。
fn build_tool_result_content_blocks_value(
    blocks: &[poem_protocol::ToolResultContentBlock],
    is_error: bool,
) -> serde_json::Value {
    serde_json::Value::Array(
        blocks
            .iter()
            .filter(|block| {
                !is_error || matches!(block, poem_protocol::ToolResultContentBlock::Text { .. })
            })
            .map(|block| match block {
                poem_protocol::ToolResultContentBlock::Text { text } => {
                    serde_json::json!({
                        "type": "text",
                        "text": text
                    })
                }
                poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
                    serde_json::json!({
                        "type": "tool_reference",
                        "tool_name": tool_name
                    })
                }
                poem_protocol::ToolResultContentBlock::Image { media_type, data } => {
                    serde_json::json!({
                        "type": "image",
                        "source": {
                            "type": "base64",
                            "media_type": media_type,
                            "data": data
                        }
                    })
                }
            })
            .collect(),
    )
}

async fn sleep_or_cancel(duration: Duration, request: &ModelRequest) -> Result<(), ApiError> {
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

/// Exponential backoff for transient provider failures.
///
/// The configured interval is the first retry delay. Delays double on each
/// subsequent retry and are capped so ten retries do not leave the process
/// asleep for an unbounded amount of time.
fn retry_delay_for_attempt(initial: Duration, retry_number: u32) -> Duration {
    const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);
    let mut delay = initial;
    for _ in 1..retry_number {
        delay = delay.saturating_mul(2);
        if delay >= MAX_RETRY_DELAY {
            return MAX_RETRY_DELAY;
        }
    }
    delay.min(MAX_RETRY_DELAY)
}

/// Wire protocol for `RealModelProvider::stream_with_callback_retries`, carrying the
/// already-built request body for that protocol.
#[derive(Clone, Copy)]
enum CallbackStreamTarget<'a> {
    OpenAi { body: &'a serde_json::Value },
    Anthropic { body: &'a AnthropicRequest },
}

/// The timeout must wrap the pending read itself, not run only before it.
async fn read_model_chunk<S>(
    stream: &mut S,
    request: &ModelRequest,
    idle_timeout: Duration,
) -> Result<Option<Result<bytes::Bytes, reqwest::Error>>, ApiError>
where
    S: tokio_stream::Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Unpin,
{
    select_or_cancel(
        async {
            tokio::time::timeout(idle_timeout, stream.next())
                .await
                .map_err(|_| ApiError::TimedOut {
                    reason: format!(
                        "Model stream received no data for {} seconds",
                        idle_timeout.as_secs()
                    ),
                })
        },
        request,
    )
    .await?
}

#[cfg(test)]
mod stream_transport_tests {
    use super::*;

    fn request() -> ModelRequest {
        ModelRequest::new(
            SessionId::generated(),
            "fixture",
            vec![Message::text(MessageRole::User, "hi")],
        )
        .unwrap()
    }

    #[test]
    fn terminal_detection_requires_a_complete_frame() {
        assert!(!sse_stream_is_finished("data: [DONE]\n", "[DONE]"));
        assert!(sse_stream_is_finished("data:[DONE]\r\n\r\n", "[DONE]"));
        assert!(sse_stream_is_finished(
            "data:{\"type\":\"message_stop\"}\n\n",
            "message_stop"
        ));
        assert!(sse_stream_is_finished(
            "data: {\"type\":\"response.completed\"}\n\n",
            "response.completed"
        ));
        assert!(!sse_stream_is_finished(
            "data: {\"text\":\"[DONE]\"}\n\n",
            "[DONE]"
        ));
    }

    #[tokio::test(start_paused = true)]
    async fn idle_timeout_interrupts_a_pending_network_read() {
        let mut stream = futures::stream::pending::<Result<bytes::Bytes, reqwest::Error>>();
        let start = tokio::time::Instant::now();
        assert!(matches!(
            read_model_chunk(&mut stream, &request(), Duration::from_secs(60)).await,
            Err(ApiError::TimedOut { .. })
        ));
        assert_eq!(start.elapsed(), Duration::from_secs(60));
    }

    #[tokio::test(start_paused = true)]
    async fn cancellation_interrupts_a_pending_network_read() {
        let token = crate::ApiCancellationToken::new();
        let request = request().with_cancellation_token(token.clone());
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            token.cancel();
        });
        let mut stream = futures::stream::pending::<Result<bytes::Bytes, reqwest::Error>>();
        assert!(matches!(
            read_model_chunk(&mut stream, &request, Duration::from_secs(60)).await,
            Err(ApiError::Cancelled)
        ));
    }
}

/// Only complete SSE frames can terminate a stream; a split terminal frame waits for more bytes.
fn sse_stream_is_finished(mut buffer: &str, terminal_type: &str) -> bool {
    while let Some(end) = find_sse_event_boundary(buffer) {
        let frame = &buffer[..end];
        buffer = &buffer[end..];
        for line in frame.lines() {
            if let Some(data) = line.strip_prefix("data:").map(str::trim) {
                if data == "[DONE]"
                    || serde_json::from_str::<serde_json::Value>(data)
                        .ok()
                        .is_some_and(|value| value["type"].as_str() == Some(terminal_type))
                {
                    return true;
                }
            }
        }
    }
    false
}

async fn select_or_cancel<F, T>(future: F, request: &ModelRequest) -> Result<T, ApiError>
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

fn ensure_stream_block_slot(blocks: &mut Vec<Option<StreamContentBlock>>, index: usize) {
    while blocks.len() <= index {
        blocks.push(None);
    }
}

/// 合并 Anthropic streaming usage。
///
/// Anthropic 的 message_delta usage 字段是当前累计值，不是增量；因此这里采用
/// “字段存在则覆盖”的语义，避免多个 message_delta 把 output_tokens 重复相加。
fn merge_stream_usage(total: &mut Usage, update: &AnthropicUsage) {
    if let Some(input_tokens) = update.input_tokens {
        total.input_tokens = input_tokens;
    }
    if let Some(output_tokens) = update.output_tokens {
        total.output_tokens = output_tokens;
    }
    if let Some(cache_creation_tokens) = update.cache_creation_input_tokens {
        total.cache_creation_tokens = cache_creation_tokens;
    }
    if let Some(cache_read_tokens) = update.cache_read_input_tokens {
        total.cache_read_tokens = cache_read_tokens;
    }
}

impl ModelProvider for RealModelProvider {
    fn name(&self) -> &'static str {
        // 泄漏一个 Box<str> 来获得 'static 生命周期。
        // 这只在进程启动时发生一次，不会累积。
        Box::leak(self.config.provider_name.clone().into_boxed_str())
    }

    fn stream_message_with_callback(
        &self,
        request: ModelRequest,
        callback: &mut crate::ModelEventCallback<'_>,
    ) -> Result<ModelStreamResponse, ApiError> {
        let provider = self.clone();
        run_async_provider_callback(provider, request, callback)
    }

    /// 当已有 tokio runtime 时会使用 `Handle::current().block_on()` 在独立线程中执行。
    fn stream_message(&self, request: ModelRequest) -> Result<ModelStreamResponse, ApiError> {
        let provider = self.clone();
        // 尝试获取当前 tokio runtime handle；如果没有则创建新的
        let result = match tokio::runtime::Handle::try_current() {
            Ok(handle) => {
                // 在独立线程中执行，避免阻塞 tokio runtime。
                // handle.block_on() 会阻塞当前 runtime 工作线程，
                // 导致整个 runtime 无法调度其他任务。
                std::thread::spawn(move || handle.block_on(provider.stream_message_async(request)))
                    .join()
                    .map_err(|_| ApiError::Http {
                        reason: t("api.apiRequestThreadFailed"),
                    })?
            }
            Err(_) => {
                let rt = tokio::runtime::Runtime::new().map_err(|e| ApiError::Http {
                    reason: t_with_params(
                        "api.createTokioRuntimeFailed",
                        &[("error", &e.to_string())],
                    ),
                })?;
                rt.block_on(provider.stream_message_async(request))
            }
        };
        if let Ok(response) = &result {
            poem_telemetry::runtime_metrics().record_provider_usage(
                response.usage.input_tokens,
                response.usage.output_tokens,
                response.usage.cache_creation_tokens,
                response.usage.cache_read_tokens,
            );
        }
        result
    }
}

fn run_async_provider_callback(
    provider: RealModelProvider,
    request: ModelRequest,
    callback: &mut crate::ModelEventCallback<'_>,
) -> Result<ModelStreamResponse, ApiError> {
    std::thread::scope(|scope| {
        let join = scope.spawn(|| {
            let runtime =
                tokio::runtime::Runtime::new().map_err(|error| ApiError::ProviderUnavailable {
                    reason: t_with_params(
                        "api.createTokioRuntimeFailed2",
                        &[("error", &error.to_string())],
                    ),
                })?;
            runtime.block_on(provider.stream_message_async_with_callback(request, Some(callback)))
        });
        join.join().map_err(|_| ApiError::ProviderUnavailable {
            reason: t("api.apiRequestThreadFailed"),
        })?
    })
}
///
/// 支持三种行分隔符：`\n\n`、`\r\n\r\n` 和 `\r\r`。
/// 返回值是边界结束位置的字节偏移。
fn find_sse_event_boundary(buffer: &str) -> Option<usize> {
    // 优先查找 \r\n\r\n（最长匹配，避免 \n\n 误匹配）
    if let Some(pos) = buffer.find("\r\n\r\n") {
        return Some(pos + 4);
    }
    // 查找 \n\n
    if let Some(pos) = buffer.find("\n\n") {
        return Some(pos + 2);
    }
    // 查找 \r\r
    if let Some(pos) = buffer.find("\r\r") {
        return Some(pos + 2);
    }
    None
}

/// 分类 reqwest 错误。
fn classify_reqwest_error(error: reqwest::Error) -> ApiError {
    if error.is_timeout() {
        // The reason stays raw: callers (e.g. `core.timeout`) add their own
        // "请求超时：" prefix, so wrapping it here would duplicate the prefix.
        ApiError::TimedOut {
            reason: error.to_string(),
        }
    } else if error.is_connect() {
        ApiError::Http {
            reason: t_with_params("api.connectionFailed", &[("error", &error.to_string())]),
        }
    } else if error.is_request() {
        ApiError::Http {
            reason: t_with_params("api.requestBuildFailed", &[("error", &error.to_string())]),
        }
    } else {
        ApiError::Http {
            reason: t_with_params("api.httpRequestFailed", &[("error", &error.to_string())]),
        }
    }
}

fn requires_responses_input(error: &ApiError) -> bool {
    matches!(error, ApiError::InvalidRequest { reason }
        if reason.contains("400") && reason.contains("One of")
            && reason.contains("previous_response_id")
            && reason.contains("input") && reason.contains("must be provided"))
}

/// 按旧版 TypeScript 的 Anthropic provider 规则把 base URL 转成消息接口地址。
pub(crate) fn messages_endpoint_from_base_url(base_url: &str) -> String {
    let normalized_base_url = {
        let trimmed = base_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            "https://api.anthropic.com"
        } else {
            trimmed
        }
    };
    if normalized_base_url.ends_with("/v1/messages") {
        normalized_base_url.to_string()
    } else if normalized_base_url.ends_with("/v1") {
        format!("{normalized_base_url}/messages")
    } else {
        format!("{normalized_base_url}/v1/messages")
    }
}

/// 按旧版 TypeScript 的 OpenAI provider 规则把 base URL 转成 chat completions 地址。
///
/// Azure OpenAI 和 Azure AI Foundry 的 URL 格式与标准 OpenAI 不同：
/// - Azure OpenAI: `https://{resource}.openai.azure.com/openai/deployments/{deployment}/chat/completions?api-version={version}`
/// - Azure Foundry: `https://{endpoint}/models/{model}/chat/completions?api-version={version}`
/// 当 base_url 已包含 `/chat/completions` 时直接返回；否则按 provider 类型拼接。
fn chat_completions_endpoint_from_base_url(base_url: &str) -> String {
    let normalized_base_url = {
        let trimmed = base_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            "https://api.openai.com"
        } else {
            trimmed
        }
    };
    if normalized_base_url.ends_with("/v1/chat/completions") {
        normalized_base_url.to_string()
    } else if normalized_base_url.ends_with("/v1") {
        format!("{normalized_base_url}/chat/completions")
    } else {
        format!("{normalized_base_url}/v1/chat/completions")
    }
}

/// 为 Azure/Foundry provider 构造请求 URL（含 api-version 查询参数）。
///
/// Azure OpenAI 部署 URL 格式：
///   `https://{resource}.openai.azure.com/openai/deployments/{deployment}/chat/completions?api-version={api_version}`
///
/// Azure AI Foundry 模型 URL 格式：
///   `https://{endpoint}/models/{model}/chat/completions?api-version={api_version}`
///
/// `base_url` 应为资源端点根（如 `https://myresource.openai.azure.com` 或
/// `https://myendpoint.services.ai.azure.com`）。`model_or_deployment` 是 Azure
/// 部署名（Azure OpenAI）或模型名（Foundry）。
fn azure_foundry_chat_completions_url(
    base_url: &str,
    model_or_deployment: &str,
    api_version: &str,
) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    // 如果用户已提供完整 chat completions 路径，只追加 api-version。
    if trimmed.ends_with("/chat/completions") {
        let separator = if trimmed.contains('?') { '&' } else { '?' };
        return format!("{trimmed}{separator}api-version={api_version}");
    }
    // Azure OpenAI: base_url 包含 openai.azure.com
    if trimmed.contains("openai.azure.com") {
        format!(
            "{trimmed}/openai/deployments/{model_or_deployment}/chat/completions?api-version={api_version}"
        )
    } else {
        // Azure AI Foundry: base_url 是端点根
        format!("{trimmed}/models/{model_or_deployment}/chat/completions?api-version={api_version}")
    }
}

/// 判断 provider 是否为 Azure OpenAI。
fn is_azure_provider(provider_name: &str) -> bool {
    matches!(provider_name.trim().to_ascii_lowercase().as_str(), "azure")
}

/// 判断 provider 是否为 Azure AI Foundry。
fn is_foundry_provider(provider_name: &str) -> bool {
    matches!(
        provider_name.trim().to_ascii_lowercase().as_str(),
        "foundry"
    )
}

/// 获取 provider 的默认 base URL。
fn default_base_url_for_provider(provider_name: &str) -> &'static str {
    match provider_name.trim().to_ascii_lowercase().as_str() {
        "openai" => "https://api.openai.com",
        "deepseek" => "https://api.deepseek.com",
        "moonshot" => "https://api.moonshot.cn",
        "openrouter" => "https://openrouter.ai/api",
        "alibaba" | "qwen" => "https://dashscope.aliyuncs.com/compatible-mode",
        "zhipu" => "https://open.bigmodel.cn/api/paas",
        "google" | "vertex" => "https://generativelanguage.googleapis.com",
        "baidu" => "https://aip.baidubce.com/rpc/2.0/ai_custom/v1/wenxinworkshop/chat",
        "minimax" => "https://api.minimax.chat",
        "azure" => "https://resources.openai.azure.com", // 默认根；实际 URL 由用户 base_url 指定资源端点
        "foundry" => "https://resources.services.ai.azure.com", // 同上；实际 URL 资源特定
        "bedrock" | "aws-bedrock" | "amazon-bedrock" => {
            "https://bedrock-runtime.us-east-1.amazonaws.com"
        }
        _ => "https://api.openai.com",
    }
}

/// 判断 base URL 是否指向本机回环地址，以便保持旧版本地调试请求不走代理。
pub(crate) fn is_loopback_base_url(base_url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(base_url.trim()) else {
        return false;
    };
    match url.host_str().map(|host| host.trim_matches(['[', ']'])) {
        Some(host) if host.eq_ignore_ascii_case("localhost") => true,
        Some(host) => host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

/// 判断 provider 是否按 TS 归类为 OpenAI-compatible。
pub(crate) fn is_openai_compatible_provider(provider_name: &str) -> bool {
    matches!(
        provider_name.trim().to_ascii_lowercase().as_str(),
        "openai"
            | "azure"
            | "deepseek"
            | "moonshot"
            | "openrouter"
            | "alibaba"
            | "zhipu"
            | "google"
            | "vertex"
            | "foundry"
            | "baidu"
            | "minimax"
    )
}

/// 判断 provider 是否按 AWS Bedrock Runtime 原生链路发送。
fn is_bedrock_provider(provider_name: &str) -> bool {
    matches!(
        provider_name.trim().to_ascii_lowercase().as_str(),
        "bedrock" | "aws-bedrock" | "amazon-bedrock"
    )
}

/// 根据环境变量推断 provider 类型。
///
/// 对齐 TS `src/utils/model/providers.ts` 中的 provider 检测逻辑。
/// 按优先级检测: POEM_CODE_USE_BEDROCK → POEM_CODE_USE_VERTEX → POEM_CODE_USE_FOUNDRY。
/// 如果未设置任何环境变量，返回 `None`。
pub fn detect_provider_from_env() -> Option<&'static str> {
    let is_truthy = |key: &str| -> bool {
        std::env::var(key).ok().is_some_and(|value| {
            !value.trim().is_empty()
                && value.trim() != "0"
                && value.trim().to_ascii_lowercase() != "false"
        })
    };
    if is_truthy("POEM_CODE_USE_BEDROCK") {
        return Some("bedrock");
    }
    if is_truthy("POEM_CODE_USE_VERTEX") {
        return Some("vertex");
    }
    if is_truthy("POEM_CODE_USE_FOUNDRY") {
        return Some("foundry");
    }
    None
}

/// 根据 base URL 模式推断 provider 类型。
///
/// 对齐 TS `src/utils/model/providers.ts` 中的 URL 匹配逻辑。
/// 如果 URL 无法识别，返回 `None`。
pub fn detect_provider_from_url(base_url: &str) -> Option<&'static str> {
    let lower = base_url.to_ascii_lowercase();
    if lower.contains("bedrock") && lower.contains("amazonaws.com") {
        return Some("bedrock");
    }
    if lower.contains("vertex")
        || (lower.contains("googleapis.com") && lower.contains("aiplatform"))
    {
        return Some("vertex");
    }
    if lower.contains("services.ai.azure.com") || lower.contains("azure.com") {
        return Some("azure");
    }
    if lower.contains("openai.com") {
        return Some("openai");
    }
    if lower.contains("deepseek.com") {
        return Some("deepseek");
    }
    if lower.contains("anthropic.com") {
        return Some("poemai");
    }
    None
}

/// 跨 provider 模型 ID 映射。
///
/// 对齐 TS `src/utils/model/configs.ts` 中的模型配置。
/// 每个 provider 使用不同的模型 ID 前缀和格式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelConfig {
    /// Anthropic 直接 API 的模型 ID。
    pub first_party: &'static str,
    /// AWS Bedrock 的模型 ID（包含推理配置文件前缀）。
    pub bedrock: &'static str,
    /// Google Vertex AI 的模型 ID。
    pub vertex: &'static str,
    /// Azure Foundry 的模型 ID。
    pub foundry: &'static str,
}

/// 已知模型配置列表。
///
/// 对齐 TS `src/utils/model/configs.ts` 中的 POEM_*_CONFIG。
pub static MODEL_CONFIGS: &[ModelConfig] = &[
    ModelConfig {
        first_party: "poem-3-7-sonnet-20250219",
        bedrock: "us.poemai.poem-3-7-sonnet-20250219-v1:0",
        vertex: "poem-3-7-sonnet@20250219",
        foundry: "poem-3-7-sonnet",
    },
    ModelConfig {
        first_party: "poem-3-5-sonnet-20241022",
        bedrock: "poemai.poem-3-5-sonnet-20241022-v2:0",
        vertex: "poem-3-5-sonnet-v2@20241022",
        foundry: "poem-3-5-sonnet",
    },
    ModelConfig {
        first_party: "poem-3-5-haiku-20241022",
        bedrock: "us.poemai.poem-3-5-haiku-20241022-v1:0",
        vertex: "poem-3-5-haiku@20241022",
        foundry: "poem-3-5-haiku",
    },
    ModelConfig {
        first_party: "poem-haiku-4-5-20251001",
        bedrock: "us.poemai.poem-haiku-4-5-20251001-v1:0",
        vertex: "poem-haiku-4-5@20251001",
        foundry: "poem-haiku-4-5",
    },
    ModelConfig {
        first_party: "poem-sonnet-4-20250514",
        bedrock: "us.poemai.poem-sonnet-4-20250514-v1:0",
        vertex: "poem-sonnet-4@20250514",
        foundry: "poem-sonnet-4",
    },
    ModelConfig {
        first_party: "poem-sonnet-4-5-20250929",
        bedrock: "us.poemai.poem-sonnet-4-5-20250929-v1:0",
        vertex: "poem-sonnet-4-5@20250929",
        foundry: "poem-sonnet-4-5",
    },
    ModelConfig {
        first_party: "poem-sonnet-4-6",
        bedrock: "us.poemai.poem-sonnet-4-6",
        vertex: "poem-sonnet-4-6",
        foundry: "poem-sonnet-4-6",
    },
    ModelConfig {
        first_party: "poem-opus-4-20250514",
        bedrock: "us.poemai.poem-opus-4-20250514-v1:0",
        vertex: "poem-opus-4@20250514",
        foundry: "poem-opus-4",
    },
    ModelConfig {
        first_party: "poem-opus-4-1-20250805",
        bedrock: "us.poemai.poem-opus-4-1-20250805-v1:0",
        vertex: "poem-opus-4-1@20250805",
        foundry: "poem-opus-4-1",
    },
    ModelConfig {
        first_party: "poem-opus-4-5-20251101",
        bedrock: "us.poemai.poem-opus-4-5-20251101-v1:0",
        vertex: "poem-opus-4-5@20251101",
        foundry: "poem-opus-4-5",
    },
    ModelConfig {
        first_party: "poem-opus-4-6",
        bedrock: "us.poemai.poem-opus-4-6-v1",
        vertex: "poem-opus-4-6",
        foundry: "poem-opus-4-6",
    },
];

/// 将通用模型名转换为指定 provider 的模型 ID。
///
/// `model` 是通用模型名或 provider 特定的模型 ID。
/// `provider_name` 是目标 provider。
/// 如果找不到映射，返回原始模型名。
pub fn resolve_model_id_for_provider(model: &str, provider_name: &str) -> String {
    let provider_lower = provider_name.trim().to_ascii_lowercase();
    // 如果模型名已包含 provider 特定前缀，直接返回
    if provider_lower == "bedrock" && model.contains('.') {
        return model.to_string();
    }
    // 在已知配置中查找匹配
    for config in MODEL_CONFIGS {
        if model == config.first_party
            || model == config.bedrock
            || model == config.vertex
            || model == config.foundry
        {
            return match provider_lower.as_str() {
                "bedrock" | "aws-bedrock" | "amazon-bedrock" => config.bedrock.to_string(),
                "vertex" | "google" => config.vertex.to_string(),
                "foundry" | "azure" => config.foundry.to_string(),
                _ => config.first_party.to_string(),
            };
        }
    }
    // 未知模型，返回原始名称
    model.to_string()
}

/// 解析 AWS Bedrock 凭据。
fn resolve_aws_bedrock_credentials(
    config: &RealProviderConfig,
) -> Result<cloud_auth::AwsCredentials, ApiError> {
    if let Some((access_key_id, secret_access_key)) = config.api_key.split_once(':') {
        let credentials = cloud_auth::AwsCredentials {
            access_key_id: access_key_id.trim().to_string(),
            secret_access_key: secret_access_key.trim().to_string(),
            session_token: None,
        };
        if credentials.is_complete() {
            return Ok(credentials);
        }
    }
    if let Some(credentials) = cloud_auth::aws_credentials_from_env() {
        return Ok(credentials);
    }
    if let Some(path) = cloud_auth::aws_shared_credentials_path_from_env() {
        let profile = cloud_auth::aws_profile_from_env();
        if let Some(credentials) = cloud_auth::aws_credentials_from_shared_file(&path, &profile)
            .map_err(|error| ApiError::ProviderUnavailable { reason: error })?
        {
            return Ok(credentials);
        }
    }
    Err(ApiError::ProviderUnavailable {
        reason: "AWS Bedrock credentials missing: set AWS_ACCESS_KEY_ID/AWS_SECRET_ACCESS_KEY, AWS_SHARED_CREDENTIALS_FILE, or use api_key as access_key:secret_key".to_string(),
    })
}

/// 构造 OpenAI-compatible 请求头。
fn build_openai_headers(
    config: &RealProviderConfig,
    trace_context: Option<&crate::RequestTraceContext>,
) -> reqwest::header::HeaderMap {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        "content-type",
        reqwest::header::HeaderValue::from_static("application/json"),
    );
    match config.provider_name.trim().to_ascii_lowercase().as_str() {
        "azure" => {
            // Azure OpenAI 使用 Bearer token 或 api-key header
            // 优先级：静态 bearer token > Entra ID client-credentials > api-key header
            let token = cloud_auth::azure_bearer_token(&config.api_key).or_else(|| {
                fetch_cloud_bearer_token(&config.api_key, cloud_auth::azure_bearer_token_or_fetch)
            });
            if let Some(token) = token {
                if let Ok(value) =
                    reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
                {
                    headers.insert("authorization", value);
                } else {
                    eprintln!(
                        "[WARNING] Azure Bearer token contains invalid characters for HTTP header"
                    );
                }
            } else {
                if let Ok(value) = reqwest::header::HeaderValue::from_str(&config.api_key) {
                    headers.insert("api-key", value);
                } else {
                    eprintln!(
                        "[WARNING] Azure API key contains invalid characters for HTTP header"
                    );
                }
            }
        }
        "foundry" => {
            // Azure Foundry 使用与 Azure 相同的认证方式：
            // Bearer token（Azure AD）或 api-key header
            let token = cloud_auth::azure_bearer_token(&config.api_key).or_else(|| {
                fetch_cloud_bearer_token(&config.api_key, cloud_auth::azure_bearer_token_or_fetch)
            });
            if let Some(token) = token {
                if let Ok(value) =
                    reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
                {
                    headers.insert("authorization", value);
                } else {
                    eprintln!(
                        "[WARNING] Foundry Bearer token contains invalid characters for HTTP header"
                    );
                }
            } else {
                if let Ok(value) = reqwest::header::HeaderValue::from_str(&config.api_key) {
                    headers.insert("api-key", value);
                } else {
                    eprintln!(
                        "[WARNING] Foundry API key contains invalid characters for HTTP header"
                    );
                }
            }
        }
        "google" | "vertex" => {
            // Google Vertex AI 和 Generative Language API 使用 Bearer token
            // 优先级：静态 bearer token > ADC/service account JWT > 直接 API key
            let token = cloud_auth::google_bearer_token(&config.api_key).or_else(|| {
                fetch_cloud_bearer_token(&config.api_key, cloud_auth::google_bearer_token_or_fetch)
            });
            if let Some(token) = token {
                if let Ok(value) =
                    reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
                {
                    headers.insert("authorization", value);
                } else {
                    eprintln!(
                        "[WARNING] Google Bearer token contains invalid characters for HTTP header"
                    );
                }
            } else if !config.api_key.trim().is_empty() {
                if let Ok(value) =
                    reqwest::header::HeaderValue::from_str(&format!("Bearer {}", config.api_key))
                {
                    headers.insert("authorization", value);
                } else {
                    eprintln!(
                        "[WARNING] Google API key contains invalid characters for HTTP header"
                    );
                }
            }
        }
        "alibaba" => {
            if let Ok(value) =
                reqwest::header::HeaderValue::from_str(&format!("Bearer {}", config.api_key))
            {
                headers.insert("authorization", value);
            } else {
                eprintln!("[WARNING] Alibaba API key contains invalid characters for HTTP header");
            }
            headers.insert(
                "x-dashscope-sse",
                reqwest::header::HeaderValue::from_static("enable"),
            );
        }
        "baidu" => {
            // 百度文心使用 Bearer token（通过 OAuth2 获取的 access_token）
            // 用户可将 access_token 直接作为 api_key 传入
            if let Ok(value) =
                reqwest::header::HeaderValue::from_str(&format!("Bearer {}", config.api_key))
            {
                headers.insert("authorization", value);
            } else {
                eprintln!("[WARNING] Baidu API key contains invalid characters for HTTP header");
            }
            headers.insert(
                "x-appid",
                reqwest::header::HeaderValue::from_static("poemai"),
            );
        }
        "minimax" => {
            // MiniMax 使用 Bearer token + Group ID
            // api_key 格式：group_id:api_key 或直接 api_key
            if let Ok(value) =
                reqwest::header::HeaderValue::from_str(&format!("Bearer {}", config.api_key))
            {
                headers.insert("authorization", value);
            } else {
                eprintln!("[WARNING] MiniMax API key contains invalid characters for HTTP header");
            }
        }
        _ => {
            if let Ok(value) =
                reqwest::header::HeaderValue::from_str(&format!("Bearer {}", config.api_key))
            {
                headers.insert("authorization", value);
            } else {
                eprintln!(
                    "[WARNING] Default Bearer token contains invalid characters for HTTP header"
                );
            }
        }
    }
    for (key, value) in &config.extra_headers {
        if let (Ok(name), Ok(val)) = (
            reqwest::header::HeaderName::from_bytes(key.as_bytes()),
            reqwest::header::HeaderValue::from_str(value),
        ) {
            headers.insert(name, val);
        }
    }
    append_trace_context_headers(&mut headers, trace_context);
    headers
}

fn fetch_cloud_bearer_token(
    config_api_key: &str,
    fetch: fn(&str, &reqwest::blocking::Client) -> Option<String>,
) -> Option<String> {
    let run = || secure_auth_http_client().and_then(|client| fetch(config_api_key, client));
    if tokio::runtime::Handle::try_current().is_ok() {
        // Both constructing and using a blocking reqwest client must happen
        // outside the async executor, including on its first authenticated call.
        std::thread::scope(|scope| scope.spawn(run).join().ok().flatten())
    } else {
        run()
    }
}

fn secure_auth_http_client() -> Option<&'static reqwest::blocking::Client> {
    static CLIENT: OnceLock<Result<reqwest::blocking::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .timeout(Duration::from_secs(30))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|error| {
                    t_with_params("api.authHttpClientFailed", &[("error", &error.to_string())])
                })
        })
        .as_ref()
        .ok()
}

fn append_trace_context_headers(
    headers: &mut reqwest::header::HeaderMap,
    trace_context: Option<&crate::RequestTraceContext>,
) {
    let Some(trace_context) = trace_context else {
        return;
    };
    if let Ok(value) = reqwest::header::HeaderValue::from_str(trace_context.traceparent()) {
        headers.insert("traceparent", value);
    } else {
        tracing::warn!("invalid traceparent omitted from provider request");
    }
    if let Some(tracestate) = trace_context.tracestate() {
        if let Ok(value) = reqwest::header::HeaderValue::from_str(tracestate) {
            headers.insert("tracestate", value);
        } else {
            tracing::warn!("invalid tracestate omitted from provider request");
        }
    }
}

/// 构造 OpenAI-compatible chat completions 请求体。
fn build_openai_chat_request(
    request: &ModelRequest,
    config: &RealProviderConfig,
) -> Result<serde_json::Value, ApiError> {
    let mut messages = Vec::new();
    // Auxiliary consumers supply their contract through the field, just as
    // Responses and Anthropic do. Dropping it silently removes their rules.
    if let Some(system) = request
        .system_prompt
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        messages.push(serde_json::json!({"role":"system", "content":system}));
    }
    for msg in &request.messages {
        if msg.role == MessageRole::System {
            let text = msg.text_content();
            if !text.is_empty() {
                messages.push(serde_json::json!({
                    "role": "system",
                    "content": text
                }));
            }
            continue;
        }

        let text = openai_text_without_tool_parts(&msg.content);
        let tool_uses: Vec<&ContentBlock> = msg
            .content
            .iter()
            .filter(|block| matches!(block, ContentBlock::ToolUse { .. }))
            .collect();
        let tool_results: Vec<&ContentBlock> = msg
            .content
            .iter()
            .filter(|block| {
                matches!(
                    block,
                    ContentBlock::ToolResult { .. } | ContentBlock::ToolResultBlocks { .. }
                )
            })
            .collect();

        if msg.role == MessageRole::Assistant {
            let has_text = !text.is_empty();
            let has_tool_calls = !tool_uses.is_empty();
            // OpenAI 要求 assistant 消息必须有 content 或 tool_calls。
            // 空 content + 无 tool_calls 的消息会导致 400 错误，跳过这种消息。
            if !has_text && !has_tool_calls {
                continue;
            }
            let mut message = serde_json::json!({
                "role": "assistant",
                "content": if has_text {
                    serde_json::Value::String(text)
                } else {
                    serde_json::Value::Null
                }
            });
            if has_tool_calls && let Some(object) = message.as_object_mut() {
                object.insert(
                    "tool_calls".to_string(),
                    serde_json::Value::Array(
                        tool_uses
                            .into_iter()
                            .map(openai_tool_call_from_content_block)
                            .collect::<Result<Vec<_>, _>>()?,
                    ),
                );
            }
            messages.push(message);
            continue;
        }

        // 关键修复：OpenAI 要求 assistant(tool_calls) 后紧跟 tool 消息。
        // User 消息可能同时包含 tool_result 和 text（如 hook context）。
        // 必须先输出 tool 消息，再输出 user text，否则 OpenAI 会报 400 配对错误。
        for tool_result in tool_results {
            if let Some(tool_message) = openai_tool_result_message_from_content_block(tool_result) {
                messages.push(tool_message);
            }
        }
        let attachments: Vec<serde_json::Value> = msg.content.iter().filter_map(|block| match block {
            ContentBlock::Image { media_type, data, detail } => {
                let mut image_url = serde_json::json!({"url":format!("data:{media_type};base64,{data}")});
                if let Some(detail) = detail { image_url["detail"] = serde_json::json!(detail); }
                Some(serde_json::json!({"type":"image_url", "image_url":image_url}))
            },
            ContentBlock::Audio { media_type, data } => Some(serde_json::json!({"type":"input_audio","input_audio":{"data":data,"format":if media_type == "audio/wav" {"wav"} else {"mp3"}}})),
            ContentBlock::Document { media_type, data } => Some(serde_json::json!({"type":"file", "file":{"filename":"attachment.pdf", "file_data":format!("data:{media_type};base64,{data}")}})),
            _ => None,
        }).collect();
        let tool_images = crate::formats::convert::tool_result_image_blocks(&msg.content);
        if !attachments.is_empty() || !tool_images.is_empty() {
            let mut content = Vec::new();
            if !text.is_empty() {
                content.push(serde_json::json!({"type":"text", "text":text}));
            }
            content.extend(attachments);
            for block in tool_images {
                match block {
                    ContentBlock::Text { text } => {
                        content.push(serde_json::json!({"type":"text", "text":text}))
                    }
                    ContentBlock::Image {
                        media_type,
                        data,
                        detail,
                    } => {
                        let mut image_url =
                            serde_json::json!({"url":format!("data:{media_type};base64,{data}")});
                        if let Some(detail) = detail {
                            image_url["detail"] = serde_json::json!(detail);
                        }
                        content
                            .push(serde_json::json!({"type":"image_url", "image_url":image_url}));
                    }
                    _ => {}
                }
            }
            messages.push(serde_json::json!({"role":msg.role.as_str(), "content":content}));
        } else if !text.is_empty() {
            messages.push(serde_json::json!({"role":msg.role.as_str(), "content":text}));
        }
    }

    // 关键修复：保证 assistant 的 tool_calls 与后续 tool 消息严格配对。
    // OpenAI 要求：assistant 消息含 N 个 tool_calls 时，后续必须有 N 个
    // tool 角色消息（每个 tool_call_id 一个）。缺失会导致 400 错误：
    // "insufficient tool messages following tool_calls message"。
    //
    // 历史损坏时必须拒绝请求，不能伪造工具执行结果继续推理。
    ensure_openai_tool_call_pairing(&mut messages)?;

    let mut body = serde_json::json!({
        "model": request.model,
        "messages": messages,
        "max_tokens": request.max_tokens.clamp(1, crate::MAX_PROVIDER_MAX_TOKENS),
        "stream": request.stream
    });
    if let Some(level) = config.custom_reasoning_effort.as_ref() {
        crate::custom_reasoning::validate_model_level(&request.model, level)?;
        body["reasoning_effort"] = serde_json::json!(level);
    }
    // 添加 sampling 参数。推理模型不接受 temperature/top_p，未知模型保留
    // 配置行为以兼容 OpenAI-compatible provider。
    if config.custom_reasoning_effort.is_none() && model_supports_sampling(&request.model) {
        if let Some(temperature) = config.temperature
            && let Some(object) = body.as_object_mut()
        {
            object.insert("temperature".to_string(), serde_json::json!(temperature));
        }
        if let Some(top_p) = config.top_p
            && let Some(object) = body.as_object_mut()
        {
            object.insert("top_p".to_string(), serde_json::json!(top_p));
        }
    }
    if !request.tools.is_empty()
        && let Some(object) = body.as_object_mut()
    {
        object.insert(
            "tools".to_string(),
            serde_json::Value::Array(
                request
                    .tools
                    .iter()
                    .filter_map(openai_tool_definition_value)
                    .collect(),
            ),
        );
    }
    Ok(body)
}

fn model_supports_sampling(model: &str) -> bool {
    let normalized = model.to_ascii_lowercase();
    !(normalized.contains("reasoning")
        || normalized.contains("thinking")
        || normalized.starts_with("o1")
        || normalized.starts_with("o3")
        || normalized.starts_with("o4"))
}

fn openai_text_without_tool_parts(content: &[ContentBlock]) -> String {
    content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.clone()),
            ContentBlock::Thinking { .. } => None,
            ContentBlock::Image { .. }
            | ContentBlock::Audio { .. }
            | ContentBlock::Document { .. } => None,
            ContentBlock::ToolUse { .. }
            | ContentBlock::ToolResult { .. }
            | ContentBlock::ToolResultBlocks { .. } => None,
        })
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 把 Anthropic tool_use 内容块转成 OpenAI tool_call。
fn openai_tool_call_from_content_block(
    block: &ContentBlock,
) -> Result<serde_json::Value, ApiError> {
    let ContentBlock::ToolUse {
        id,
        name,
        input_json,
    } = block
    else {
        return Err(ApiError::InvalidRequest {
            reason: t("api.nonToolUseToToolCall"),
        });
    };
    let input =
        serde_json::from_str::<serde_json::Value>(input_json).map_err(|error| ApiError::Parse {
            reason: t_with_params(
                "api.sessionToolUseInputJsonInvalid",
                &[("error", &error.to_string())],
            ),
        })?;
    if !input.is_object() {
        return Err(ApiError::Parse {
            reason: t("api.sessionToolUseInputJsonMustBeObject"),
        });
    }
    Ok(serde_json::json!({
        "id": id.as_str(),
        "type": "function",
        "function": {
            "name": normalize_openai_tool_name(name),
            "arguments": input.to_string()
        }
    }))
}

/// 把 Anthropic tool_result 内容块转成 OpenAI tool message。
fn openai_tool_result_message_from_content_block(
    block: &ContentBlock,
) -> Option<serde_json::Value> {
    let (id, text, error) = match block {
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => (tool_use_id.as_str(), content.clone(), *is_error),
        ContentBlock::ToolResultBlocks {
            tool_use_id,
            content,
            is_error,
        } => (
            tool_use_id.as_str(),
            content
                .iter()
                .map(tool_result_inner_content_block_text)
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n"),
            *is_error,
        ),
        _ => return None,
    };
    Some(serde_json::json!({"role":"tool", "tool_call_id":id,
        "content":if error { format!("[error] {text}") } else { text }}))
}

/// 保证 OpenAI chat 请求中 assistant tool_calls 与 tool 消息严格配对。
///
/// OpenAI 要求：assistant(tool_calls) 后必须**直接**跟每个 tool_call_id 对应的 tool 消息，
/// 中间不能有其他消息（包括 user 消息）。
///
/// 此函数严格校验 ID 的完整性和唯一性，再把 tool 消息移动到对应 assistant 后。
/// 缺失、重复或孤立的结果代表会话历史已损坏，必须 fail-closed。
fn ensure_openai_tool_call_pairing(messages: &mut Vec<serde_json::Value>) -> Result<(), ApiError> {
    // 第一遍：收集所有 assistant tool_call_id 与其消息索引
    let mut assistant_tool_calls: Vec<(usize, Vec<String>)> = Vec::new();
    for (idx, msg) in messages.iter().enumerate() {
        if msg.get("role").and_then(|v| v.as_str()) == Some("assistant") {
            if let Some(tool_calls) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                let ids = tool_calls
                    .iter()
                    .map(|tool_call| {
                        tool_call
                            .get("id")
                            .and_then(|value| value.as_str())
                            .filter(|id| !id.trim().is_empty())
                            .map(str::to_string)
                            .ok_or_else(|| ApiError::InvalidRequest {
                                reason: t("api.openaiAssistantToolCallMissingId"),
                            })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                if !ids.is_empty() {
                    assistant_tool_calls.push((idx, ids));
                }
            }
        }
    }

    if assistant_tool_calls.is_empty() {
        if messages
            .iter()
            .any(|message| message.get("role").and_then(|value| value.as_str()) == Some("tool"))
        {
            return Err(ApiError::InvalidRequest {
                reason: t("api.openaiSessionOrphanToolResult"),
            });
        }
        return Ok(());
    }

    // 收集所有需要的 tool_call_ids
    let mut all_tool_call_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (_, ids) in &assistant_tool_calls {
        for id in ids {
            if !all_tool_call_ids.insert(id.clone()) {
                return Err(ApiError::InvalidRequest {
                    reason: t_with_params("api.openaiSessionDuplicateToolCallId", &[("id", id)]),
                });
            }
        }
    }

    // 第二遍：收集所有 tool 消息，按 tool_call_id 索引
    let mut tool_messages_by_id: std::collections::HashMap<String, (usize, serde_json::Value)> =
        std::collections::HashMap::new();
    for (idx, msg) in messages.iter().enumerate() {
        if msg.get("role").and_then(|v| v.as_str()) == Some("tool") {
            let id = msg
                .get("tool_call_id")
                .and_then(|value| value.as_str())
                .filter(|id| !id.trim().is_empty())
                .ok_or_else(|| ApiError::InvalidRequest {
                    reason: t("api.openaiToolResultMissingToolCallId"),
                })?;
            if !all_tool_call_ids.contains(id) {
                return Err(ApiError::InvalidRequest {
                    reason: t_with_params("api.openaiSessionOrphanToolResultById", &[("id", id)]),
                });
            }
            if tool_messages_by_id
                .insert(id.to_string(), (idx, msg.clone()))
                .is_some()
            {
                return Err(ApiError::InvalidRequest {
                    reason: t_with_params("api.openaiSessionDuplicateToolResultId", &[("id", id)]),
                });
            }
        }
    }

    let missing_results = all_tool_call_ids
        .iter()
        .filter(|id| !tool_messages_by_id.contains_key(*id))
        .cloned()
        .collect::<Vec<_>>();
    if !missing_results.is_empty() {
        return Err(ApiError::InvalidRequest {
            reason: t_with_params(
                "api.openaiSessionMissingToolResults",
                &[("ids", &missing_results.join(", "))],
            ),
        });
    }

    // 构建新消息序列
    let mut new_messages: Vec<serde_json::Value> = Vec::new();
    let mut used_tool_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

    for msg in messages.iter() {
        let role = msg.get("role").and_then(|v| v.as_str());

        // 跳过原位置的 tool 消息（会在对应 assistant 后重新插入）
        if role == Some("tool") {
            continue;
        }

        // 添加当前消息
        new_messages.push(msg.clone());

        // 如果是 assistant(tool_calls)，在其后立即插入所有对应的 tool 消息
        if role == Some("assistant") {
            if let Some(tool_calls) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                for tc in tool_calls {
                    let id = match tc.get("id").and_then(|v| v.as_str()) {
                        Some(id) => id.to_string(),
                        None => continue,
                    };

                    // 查找对应的 tool 消息
                    let Some((_, tool_msg)) = tool_messages_by_id.get(&id) else {
                        return Err(ApiError::InvalidRequest {
                            reason: t_with_params(
                                "api.openaiSessionMissingToolResults",
                                &[("ids", &id)],
                            ),
                        });
                    };
                    new_messages.push(tool_msg.clone());
                    used_tool_ids.insert(id);
                }
            }
        }
    }

    debug_assert_eq!(used_tool_ids, all_tool_call_ids);

    *messages = new_messages;
    Ok(())
}

/// 把结构化工具结果内部块压成 OpenAI tool message 文本。
fn tool_result_inner_content_block_text(block: &poem_protocol::ToolResultContentBlock) -> String {
    match block {
        poem_protocol::ToolResultContentBlock::Text { text } => text.clone(),
        poem_protocol::ToolResultContentBlock::ToolReference { tool_name } => {
            format!("[tool_reference:{tool_name}]")
        }
        poem_protocol::ToolResultContentBlock::Image { .. } => String::new(),
    }
}

/// 把工具定义转成 OpenAI function tool。
fn openai_tool_definition_value(tool: &crate::ToolDefinition) -> Option<serde_json::Value> {
    if tool.name.trim().is_empty() || tool.input_schema_json.trim().is_empty() {
        return None;
    }
    let parameters = serde_json::from_str::<serde_json::Value>(&tool.input_schema_json)
        .unwrap_or_else(|_| {
            serde_json::json!({
                "type": "object",
                "properties": {}
            })
        });
    Some(serde_json::json!({
        "type": "function",
        "function": {
            "name": normalize_openai_tool_name(&tool.name),
            "description": tool.description,
            "parameters": strip_anthropic_only_fields(parameters)
        }
    }))
}

/// 移除 OpenAI 不接受的 Anthropic-only schema 字段。
fn strip_anthropic_only_fields(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Array(values) => serde_json::Value::Array(
            values
                .into_iter()
                .map(strip_anthropic_only_fields)
                .collect(),
        ),
        serde_json::Value::Object(map) => serde_json::Value::Object(
            map.into_iter()
                .filter(|(key, _)| {
                    !matches!(
                        key.as_str(),
                        "cache_control" | "defer_loading" | "eager_input_streaming" | "$schema"
                    )
                })
                .map(|(key, value)| (key, strip_anthropic_only_fields(value)))
                .collect(),
        ),
        other => other,
    }
}

/// 归一化 OpenAI function tool 名称。
fn normalize_openai_tool_name(name: &str) -> String {
    let normalized: String = name
        .trim()
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
                ch
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    if normalized.is_empty() {
        "tool".to_string()
    } else {
        normalized
    }
}

fn normalize_returned_openai_tool_name(name: Option<&str>) -> Option<String> {
    let name = name?.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// 分类 HTTP 状态码。
///
/// `status` 是 HTTP 状态码；`body` 是响应体文本；`retry_after` 是 Retry-After 头值。
/// 返回值是对应的 API 错误，包含精确的错误分类。
fn classify_http_status(status: u16, body: &str, retry_after: Option<&str>) -> ApiError {
    let error_message = if let Some(error_resp) = parse_anthropic_error(body) {
        let msg = format!("{}: {}", error_resp.error_type, error_resp.message);
        // 检测 prompt 过长错误
        if status == 400 && crate::streaming::is_prompt_too_long_error(&msg) {
            return ApiError::PromptTooLong { reason: msg };
        }
        // 检测 max_tokens 错误
        if status == 400 && msg.contains("max_tokens") {
            return ApiError::MaxOutputTokens { reason: msg };
        }
        msg
    } else {
        let msg = body.to_string();
        if status == 400 && crate::streaming::is_prompt_too_long_error(&msg) {
            return ApiError::PromptTooLong { reason: msg };
        }
        msg
    };

    // OpenAI-compatible providers commonly return model capability failures as
    // HTTP 404 (rather than 400). This is a permanent profile/model mismatch,
    // not a transient transport failure, so it must never enter retry loops.
    if status == 404 && is_model_unavailable_error(&error_message) {
        return ApiError::InvalidRequest {
            reason: format!(
                "模型不可用：当前 API 账户或账户组不支持请求模型。请检查 API profile、账户权限或切换到该服务实际支持的模型。原始响应：{error_message}"
            ),
        };
    }

    match status {
        401 => ApiError::InvalidRequest {
            reason: t_with_params(
                "api.authFailed",
                &[
                    ("status", &status.to_string()),
                    ("error_message", &error_message),
                ],
            ),
        },
        403 => ApiError::InvalidRequest {
            reason: t_with_params(
                "api.permissionDenied",
                &[
                    ("status", &status.to_string()),
                    ("error_message", &error_message),
                ],
            ),
        },
        429 => {
            let retry_after_seconds = retry_after.and_then(|v| v.trim().parse::<u64>().ok());
            ApiError::RateLimit {
                reason: t_with_params(
                    "api.rateLimited",
                    &[
                        ("status", &status.to_string()),
                        ("error_message", &error_message),
                    ],
                ),
                retry_after_seconds,
            }
        }
        400 => ApiError::InvalidRequest {
            reason: t_with_params(
                "api.invalidRequest",
                &[
                    ("status", &status.to_string()),
                    ("error_message", &error_message),
                ],
            ),
        },
        500..=599 => ApiError::ProviderUnavailable {
            reason: t_with_params(
                "api.serverError",
                &[
                    ("status", &status.to_string()),
                    ("error_message", &error_message),
                ],
            ),
        },
        404 => ApiError::InvalidRequest {
            reason: format!(
                "请求资源不存在（HTTP 404）：请检查 API 地址、协议路径和模型配置。原始响应：{error_message}"
            ),
        },
        _ => ApiError::Http {
            reason: format!("HTTP {status}: {error_message}"),
        },
    }
}

fn is_model_unavailable_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("model_not_found")
        || lower.contains("model not found")
        || lower.contains("not supported by any configured account")
        || lower.contains("does not exist")
        || lower.contains("unknown model")
}

fn parse_anthropic_error(body: &str) -> Option<AnthropicError> {
    serde_json::from_str::<AnthropicErrorEnvelope>(body)
        .map(|envelope| envelope.error)
        .or_else(|_| serde_json::from_str::<AnthropicError>(body))
        .ok()
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn prompt_cloud_auth_fallback_runs_outside_the_async_executor() {
        fn fixture(_: &str, _: &reqwest::blocking::Client) -> Option<String> {
            assert!(tokio::runtime::Handle::try_current().is_err());
            Some("offline-auth-fixture".into())
        }
        assert_eq!(
            super::fetch_cloud_bearer_token("fixture", fixture).as_deref(),
            Some("offline-auth-fixture")
        );
    }

    #[test]
    fn responses_gateway_detection_handles_paths_not_query_strings() {
        use crate::formats::{ApiFormat, responses::responses_endpoint_from_base_url};
        assert_eq!(
            ApiFormat::from_url("https://gw.test/proxy/responses/?api-version=1"),
            Some(ApiFormat::OpenAiResponses)
        );
        assert_eq!(
            ApiFormat::from_url("https://gw.test/v1?next=/v1/responses"),
            None
        );
        assert_eq!(
            responses_endpoint_from_base_url("https://gw.test/v1/chat/completions"),
            "https://gw.test/v1/responses"
        );
        assert_eq!(
            responses_endpoint_from_base_url("https://gw.test/proxy/responses/?api-version=1"),
            "https://gw.test/proxy/responses?api-version=1"
        );
        assert!(!super::requires_responses_input(
            &crate::ApiError::InvalidRequest {
                reason: "400 invalid model".into()
            }
        ));
    }

    #[tokio::test]
    async fn responses_gateway_retries_rejected_child_input_and_remembers_model() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{body_partial_json, method, path},
        };
        for stream in [false, true] {
            let server = MockServer::start().await;
            Mock::given(method("POST")).and(path("/v1/chat/completions"))
                .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({"error":{"type":"invalid_request_error","message":"One of \"input\" or \"previous_response_id\" or 'prompt' or 'conversation' must be provided."}})))
                .expect(1).mount(&server).await;
            let answer = if stream {
                ResponseTemplate::new(200).insert_header("content-type", "text/event-stream").set_body_string(concat!(
                    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"child ok\",\"output_index\":0}\n\n",
                    "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n"))
            } else {
                ResponseTemplate::new(200).set_body_json(serde_json::json!({"status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"child ok"}]}],"usage":{"input_tokens":1,"output_tokens":1}}))
            };
            Mock::given(method("POST")).and(path("/v1/responses"))
                .and(body_partial_json(serde_json::json!({"model":"child-model","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"inspect child task"}]}]})))
                .respond_with(answer).expect(2).mount(&server).await;
            let provider = RealModelProvider::new(RealProviderConfig {
                provider_name: "openai".into(),
                base_url: format!("{}/v1/chat/completions", server.uri()),
                api_key: "fixture-only".into(),
                model: "child-model".into(),
                api_format: Some("openai".into()),
                max_retries: 0,
                ..Default::default()
            })
            .unwrap();
            for _ in 0..2 {
                let request = ModelRequest::new(
                    SessionId::new("child-route").unwrap(),
                    "child-model",
                    vec![Message::text(MessageRole::User, "inspect child task")],
                )
                .unwrap()
                .with_stream(stream);
                let mut observed = 0;
                let mut callback: crate::ModelEventCallback<'_> = Box::new(|_| observed += 1);
                let result = provider
                    .stream_message_async_with_callback(request, Some(&mut callback))
                    .await
                    .unwrap();
                drop(callback);
                assert!(result.events.iter().any(|e| matches!(e, QueryEvent::Message {message} if message.text_content()=="child ok")));
                if stream {
                    assert!(observed > 0);
                }
            }
            assert_eq!(
                provider.resolved_format("other-model"),
                crate::formats::ApiFormat::OpenAiChat
            );
            server.verify().await;
        }
    }

    #[test]
    fn native_audio_uses_chat_input_audio_block() {
        let request = crate::ModelRequest::new(
            poem_protocol::SessionId::new("audio-test").unwrap(),
            "audio-model",
            vec![poem_protocol::Message::new(
                poem_protocol::MessageRole::User,
                vec![poem_protocol::ContentBlock::Audio {
                    media_type: "audio/wav".into(),
                    data: "aGVsbG8=".into(),
                }],
            )],
        )
        .unwrap();
        let body =
            super::build_openai_chat_request(&request, &super::RealProviderConfig::default())
                .unwrap();
        assert_eq!(body["messages"][0]["content"][0]["type"], "input_audio");
        assert_eq!(
            body["messages"][0]["content"][0]["input_audio"]["format"],
            "wav"
        );
        assert_eq!(
            body["messages"][0]["content"][0]["input_audio"]["data"],
            "aGVsbG8="
        );
    }
    use super::*;
    use crate::formats::responses::build_responses_request;
    use poem_sandbox::{NetworkGuard, NetworkPermission};

    #[test]
    fn signed_and_redacted_thinking_survive_storage_and_native_replay() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config.clone()).unwrap();
        let scope = crate::formats::convert::reasoning_scope(&config, &config.model, "anthropic");
        let signed =
            serde_json::json!({"type":"thinking","thinking":"checked","signature":"sig+/="});
        let redacted = serde_json::json!({"type":"redacted_thinking","data":"opaque+/="});
        let mut blocks = vec![
            anthropic_content_block_to_protocol(serde_json::from_value(signed.clone()).unwrap())
                .unwrap(),
            anthropic_content_block_to_protocol(serde_json::from_value(redacted.clone()).unwrap())
                .unwrap(),
        ];
        for block in &mut blocks {
            if let ContentBlock::Thinking {
                state: Some(state), ..
            } = block
            {
                state.scope = scope.clone();
            }
        }
        let stored = serde_json::to_vec(&blocks).unwrap();
        let restored: Vec<ContentBlock> = serde_json::from_slice(&stored).unwrap();
        assert_eq!(
            provider.build_content_value(&restored),
            serde_json::json!([signed, redacted])
        );
        assert_eq!(
            provider.build_content_value_for_model(&restored, "another-model"),
            serde_json::json!([])
        );
        assert_eq!(
            provider.build_content_value(&restored),
            serde_json::json!([signed, redacted])
        );
    }

    #[test]
    fn test_provider_config_redacted() {
        let config = RealProviderConfig {
            api_key: "sk-secret-key-123".to_string(),
            ..Default::default()
        };
        let provider = RealModelProvider::new(config).unwrap();
        let summary = provider.render_redacted_config();
        assert!(summary.contains("<redacted>"));
        assert!(!summary.contains("sk-secret-key-123"));
    }

    #[test]
    fn provider_clamps_user_configured_max_tokens() {
        let provider = RealModelProvider::new(RealProviderConfig {
            max_tokens: u32::MAX,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            provider.config.max_tokens as usize,
            crate::MAX_PROVIDER_MAX_TOKENS
        );
    }

    #[test]
    fn provider_model_mapping_matches_current_ts_model_catalog() {
        assert_eq!(
            resolve_model_id_for_provider("poem-sonnet-4-6", "bedrock"),
            "us.poemai.poem-sonnet-4-6"
        );
        assert_eq!(
            resolve_model_id_for_provider("poem-opus-4-6", "bedrock"),
            "us.poemai.poem-opus-4-6-v1"
        );
        assert_eq!(
            resolve_model_id_for_provider("poem-haiku-4-5-20251001", "vertex"),
            "poem-haiku-4-5@20251001"
        );
        assert_eq!(
            resolve_model_id_for_provider("custom-provider-model", "bedrock"),
            "custom-provider-model"
        );
    }

    #[test]
    fn model_provider_network_gate_denies_unlisted_host() {
        let provider = RealModelProvider::new(RealProviderConfig {
            base_url: "https://blocked.example".to_string(),
            ..Default::default()
        })
        .unwrap()
        .with_network_guard(NetworkGuard::new(NetworkPermission::AllowDomains(vec![
            "allowed.example".to_string(),
        ])));

        let error = provider
            .check_network_egress("https://blocked.example/v1/messages")
            .unwrap_err();
        assert!(error.to_string().contains("network sandbox denied"));
    }

    #[test]
    fn model_provider_network_gate_allows_configured_subdomain() {
        let provider = RealModelProvider::new(RealProviderConfig::default())
            .unwrap()
            .with_network_guard(NetworkGuard::new(NetworkPermission::AllowDomains(vec![
                "example.com".to_string(),
            ])));

        provider
            .check_network_egress("https://api.example.com/v1/messages")
            .unwrap();
    }

    #[test]
    fn test_messages_endpoint_matches_ts_base_url_normalization() {
        assert_eq!(
            messages_endpoint_from_base_url("http://localhost:8080"),
            "http://localhost:8080/v1/messages"
        );
        assert_eq!(
            messages_endpoint_from_base_url("http://localhost:8080/"),
            "http://localhost:8080/v1/messages"
        );
        assert_eq!(
            messages_endpoint_from_base_url("http://localhost:8080/v1"),
            "http://localhost:8080/v1/messages"
        );
        assert_eq!(
            messages_endpoint_from_base_url("http://localhost:8080/v1/messages"),
            "http://localhost:8080/v1/messages"
        );
        assert_eq!(
            messages_endpoint_from_base_url("http://localhost:8080/v1/messages/"),
            "http://localhost:8080/v1/messages"
        );
    }

    #[test]
    fn test_chat_completions_endpoint_matches_ts_base_url_normalization() {
        assert_eq!(
            chat_completions_endpoint_from_base_url("http://localhost:8080"),
            "http://localhost:8080/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_endpoint_from_base_url("http://localhost:8080/"),
            "http://localhost:8080/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_endpoint_from_base_url("http://localhost:8080/v1"),
            "http://localhost:8080/v1/chat/completions"
        );
        assert_eq!(
            chat_completions_endpoint_from_base_url("http://localhost:8080/v1/chat/completions"),
            "http://localhost:8080/v1/chat/completions"
        );
    }

    #[test]
    fn prompt_chat_request_preserves_field_system_contract_and_historical_messages() {
        let request = ModelRequest::new(
            SessionId::generated(),
            "gpt-6.1-sol",
            vec![
                Message::text(MessageRole::System, "retained historical host context"),
                Message::text(MessageRole::User, "selected transcript"),
            ],
        )
        .unwrap()
        .with_system_prompt("summary output contract");
        let body = build_openai_chat_request(&request, &RealProviderConfig::default()).unwrap();
        assert_eq!(body["messages"][0]["content"], "summary output contract");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(
            body["messages"][1]["content"],
            "retained historical host context"
        );
        assert_eq!(body["messages"][2]["content"], "selected transcript");
    }

    #[test]
    fn test_build_openai_chat_request_converts_messages_and_tools_like_ts() {
        let request = ModelRequest::new(
            SessionId::new("openai-request").unwrap(),
            "gpt-test",
            vec![
                Message::text(MessageRole::System, "system prompt"),
                Message::text(MessageRole::User, "hello"),
                Message::new(
                    MessageRole::Assistant,
                    vec![ContentBlock::ToolUse {
                        id: ToolUseId::new("call_1").unwrap(),
                        name: "Read.File".to_string(),
                        input_json: r#"{"path":"README.md"}"#.to_string(),
                    }],
                ),
                Message::new(
                    MessageRole::User,
                    vec![ContentBlock::ToolResult {
                        tool_use_id: ToolUseId::new("call_1").unwrap(),
                        content: "file body".to_string(),
                        is_error: false,
                    }],
                ),
            ],
        )
        .unwrap()
        .with_stream(false)
        .with_tools(vec![
            crate::ToolDefinition::new(
                "Read.File",
                "Read files",
                r#"{"$schema":"http://json-schema.org/draft-07/schema#","type":"object","properties":{"path":{"type":"string","cache_control":{"type":"ephemeral"}}},"defer_loading":true}"#,
            )
            .with_defer_loading(true),
        ]);

        let body = build_openai_chat_request(&request, &RealProviderConfig::default()).unwrap();

        assert_eq!(body["model"], "gpt-test");
        assert_eq!(body["stream"], false);
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][1]["content"], "hello");
        assert_eq!(body["messages"][2]["content"], serde_json::Value::Null);
        assert_eq!(body["messages"][2]["tool_calls"][0]["id"], "call_1");
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["name"],
            "Read_File"
        );
        assert_eq!(body["messages"][3]["role"], "tool");
        assert_eq!(body["messages"][3]["tool_call_id"], "call_1");
        assert_eq!(body["messages"][3]["content"], "file body");
        assert_eq!(body["tools"][0]["type"], "function");
        assert_eq!(body["tools"][0]["function"]["name"], "Read_File");
        assert!(
            body["tools"][0]["function"]["parameters"]
                .get("$schema")
                .is_none()
        );
        assert!(
            body["tools"][0]["function"]["parameters"]
                .get("defer_loading")
                .is_none()
        );
        assert!(
            body["tools"][0]["function"]["parameters"]["properties"]["path"]
                .get("cache_control")
                .is_none()
        );
    }

    #[test]
    fn openai_tool_pairing_rejects_missing_result() {
        let mut messages = vec![serde_json::json!({
            "role": "assistant",
            "content": null,
            "tool_calls": [{
                "id": "call_missing",
                "type": "function",
                "function": {"name": "Read", "arguments": "{}"}
            }]
        })];

        let error = ensure_openai_tool_call_pairing(&mut messages).unwrap_err();
        assert!(matches!(error, ApiError::InvalidRequest { .. }));
        assert!(error.to_string().contains("call_missing"));
        assert_eq!(
            messages.len(),
            1,
            "validation must not partially rewrite history"
        );
    }

    #[test]
    fn openai_tool_pairing_rejects_orphan_and_duplicate_results() {
        let mut orphan = vec![serde_json::json!({
            "role": "tool",
            "tool_call_id": "call_orphan",
            "content": "unexpected"
        })];
        let error = ensure_openai_tool_call_pairing(&mut orphan).unwrap_err();
        let expected_orphan = t("api.openaiSessionOrphanToolResult");
        assert!(error.to_string().contains(&expected_orphan));

        let mut duplicate = vec![
            serde_json::json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "Read", "arguments": "{}"}
                }]
            }),
            serde_json::json!({
                "role": "tool",
                "tool_call_id": "call_1",
                "content": "first"
            }),
            serde_json::json!({
                "role": "tool",
                "tool_call_id": "call_1",
                "content": "second"
            }),
        ];
        let error = ensure_openai_tool_call_pairing(&mut duplicate).unwrap_err();
        let expected_duplicate = t_with_params(
            "api.openaiSessionDuplicateToolResultId",
            &[("id", "call_1")],
        );
        assert!(error.to_string().contains(&expected_duplicate));
    }

    #[test]
    fn openai_tool_pairing_moves_result_before_following_user_text() {
        let mut messages = vec![
            serde_json::json!({
                "role": "assistant",
                "content": null,
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "Read", "arguments": "{}"}
                }]
            }),
            serde_json::json!({"role": "user", "content": "hook context"}),
            serde_json::json!({
                "role": "tool",
                "tool_call_id": "call_1",
                "content": "body"
            }),
        ];

        ensure_openai_tool_call_pairing(&mut messages).unwrap();

        assert_eq!(messages[1]["role"], "tool");
        assert_eq!(messages[1]["tool_call_id"], "call_1");
        assert_eq!(messages[2]["role"], "user");
    }

    #[test]
    fn sampling_parameters_are_omitted_for_reasoning_models() {
        let request = ModelRequest::new(
            SessionId::new("sampling-filter").unwrap(),
            "o3-mini",
            vec![Message::text(MessageRole::User, "solve")],
        )
        .unwrap();
        let mut config = RealProviderConfig::default();
        config.temperature = Some(1.0);
        config.top_p = Some(1.0);
        let body = build_openai_chat_request(&request, &config).unwrap();
        assert!(body.get("temperature").is_none());
        assert!(body.get("top_p").is_none());
    }
    #[test]
    fn test_parse_openai_chat_response_maps_tool_calls_like_ts() {
        let session_id = SessionId::new("openai-response").unwrap();
        let response = parse_openai_chat_response(
            &session_id,
            r#"{"id":"chatcmpl_1","model":"gpt-test","choices":[{"message":{"content":"done","tool_calls":[{"id":"call_1","type":"function","function":{"name":"Read","arguments":"{\"path\":\"README.md\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":9,"completion_tokens":4}}"#,
        )
        .unwrap();

        assert_eq!(response.stop_reason, Some("tool_use".to_string()));
        assert_eq!(response.usage.input_tokens, 9);
        assert_eq!(response.usage.output_tokens, 4);
        let message = response
            .events
            .iter()
            .find_map(|event| match event {
                QueryEvent::Message { message } => Some(message),
                _ => None,
            })
            .expect("assistant message should be present");
        assert_eq!(
            message.content[0],
            ContentBlock::Text {
                text: "done".to_string()
            }
        );
        match &message.content[1] {
            ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => {
                assert_eq!(id.as_str(), "call_1");
                assert_eq!(name, "Read");
                assert_eq!(input_json, r#"{"path":"README.md"}"#);
            }
            other => panic!("expected OpenAI tool_use, got {other:?}"),
        }
    }

    #[test]
    fn test_openai_stream_chunks_accumulate_text_tool_calls_and_usage() {
        let mut events = Vec::new();
        let mut accumulator = OpenAiStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason = None;
        let mut buffer = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"hel\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"lo \",\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"Read\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"README.md\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":5}}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();

        process_openai_sse_buffer(
            &mut buffer,
            true,
            &mut events,
            &mut accumulator,
            &mut usage,
            &mut stop_reason,
        );

        assert!(buffer.is_empty());
        assert_eq!(usage.input_tokens, 7);
        assert_eq!(usage.output_tokens, 5);
        assert_eq!(stop_reason, Some("tool_use".to_string()));
        assert_eq!(
            events
                .iter()
                .filter_map(|event| match event {
                    QueryEvent::AssistantDelta { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            vec!["hel", "lo "]
        );
        let stream_events = accumulator.drain_stream_events();
        assert!(matches!(
            stream_events.as_slice(),
            [
                crate::ModelStreamEvent::ToolCallStarted { index: 0, id, name },
                crate::ModelStreamEvent::ToolCallInputDelta { index: 0, partial_json: first },
                crate::ModelStreamEvent::ToolCallInputDelta { index: 0, partial_json: second },
                crate::ModelStreamEvent::ToolCallFinished { index: 0, tool_use }
            ] if id == "call_1"
                && name == "Read"
                && first == r#"{"path":"#
                && second == r#""README.md"}"#
                && tool_use.name == "Read"
                && tool_use.input_json == r#"{"path":"README.md"}"#
        ));
        let blocks = accumulator.into_content_blocks().unwrap();
        assert_eq!(
            blocks[0],
            ContentBlock::Text {
                text: "hello ".to_string()
            }
        );
        match &blocks[1] {
            ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => {
                assert_eq!(id.as_str(), "call_1");
                assert_eq!(name, "Read");
                assert_eq!(input_json, r#"{"path":"README.md"}"#);
            }
            other => panic!("expected streamed OpenAI tool_use, got {other:?}"),
        }
    }

    #[test]
    fn test_openai_stream_tool_name_fragments_never_leak_into_text_deltas() {
        // Gateway re-sends the full tool name in later chunks and mixes
        // content with tool_calls in one delta. Name fragments must never be
        // forwarded as text, and the final name must not be duplicated.
        let mut events = Vec::new();
        let mut accumulator = OpenAiStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason = None;
        let mut buffer = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"先列出工具。\\n\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"\",\"tool_calls\":[{\"index\":0,\"id\":\"call_00_abc\",\"type\":\"function\",\"function\":{\"name\":\"McpListTools\",\"arguments\":\"\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"McpListTools\",\"arguments\":\"{\\\"server\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"McpListTools\",\"arguments\":\"\\\"computer-use\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();

        let mut forwarded: Vec<crate::ModelStreamEvent> = Vec::new();
        let mut callback: crate::ModelEventCallback<'_> =
            Box::new(|event: &crate::ModelStreamEvent| forwarded.push(event.clone()));
        process_openai_sse_buffer_with_callback(
            &mut buffer,
            true,
            &mut events,
            &mut accumulator,
            &mut usage,
            &mut stop_reason,
            Some(&mut callback),
        );
        drop(callback);

        let text_deltas: Vec<&str> = forwarded
            .iter()
            .filter_map(|event| match event {
                crate::ModelStreamEvent::Query(QueryEvent::AssistantDelta { text }) => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(text_deltas, vec!["先列出工具。\n"]);
        assert!(!text_deltas.iter().any(|text| text.contains("McpListTools")));

        let blocks = accumulator.into_content_blocks().unwrap();
        match &blocks[1] {
            ContentBlock::ToolUse { id, name, .. } => {
                assert_eq!(id.as_str(), "call_00_abc");
                assert_eq!(name, "McpListTools");
            }
            other => panic!("expected tool_use, got {other:?}"),
        }
    }

    #[test]
    fn test_openai_stream_tool_name_repeated_in_every_chunk_is_not_appended() {
        let mut events = Vec::new();
        let mut accumulator = OpenAiStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason = None;
        let mut buffer = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_01\",\"function\":{\"name\":\"computer\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"computer\",\"arguments\":\"{}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();

        process_openai_sse_buffer(
            &mut buffer,
            true,
            &mut events,
            &mut accumulator,
            &mut usage,
            &mut stop_reason,
        );

        assert!(
            !events
                .iter()
                .any(|event| matches!(event, QueryEvent::AssistantDelta { .. })),
            "tool-call name fragments must not become assistant text"
        );
        let blocks = accumulator.into_content_blocks().unwrap();
        assert_eq!(blocks.len(), 1);
        match &blocks[0] {
            ContentBlock::ToolUse { name, .. } => assert_eq!(name, "computer"),
            other => panic!("expected tool_use, got {other:?}"),
        }
    }

    #[test]
    fn test_openai_stream_callback_emits_complete_tool_lifecycle_once() {
        let mut events = Vec::new();
        let mut accumulator = OpenAiStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason = None;
        let mut buffer = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_callback\",\"function\":{\"name\":\"Read\",\"arguments\":\"{\\\"file_path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"Cargo.toml\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();
        let mut callback_events = Vec::new();
        let mut callback: crate::ModelEventCallback<'_> =
            Box::new(|event| callback_events.push(event.clone()));

        process_openai_sse_buffer_with_callback(
            &mut buffer,
            true,
            &mut events,
            &mut accumulator,
            &mut usage,
            &mut stop_reason,
            Some(&mut callback),
        );
        drop(callback);

        assert!(matches!(
            callback_events.as_slice(),
            [
                crate::ModelStreamEvent::ToolCallStarted { index: 0, id, name },
                crate::ModelStreamEvent::ToolCallInputDelta { index: 0, partial_json: first },
                crate::ModelStreamEvent::ToolCallInputDelta { index: 0, partial_json: second },
                crate::ModelStreamEvent::ToolCallFinished { index: 0, tool_use }
            ] if id == "call_callback"
                && name == "Read"
                && first == r#"{"file_path":"#
                && second == r#""Cargo.toml"}"#
                && tool_use.input_json == r#"{"file_path":"Cargo.toml"}"#
        ));
    }

    #[test]
    fn test_parse_openai_chat_response_normalizes_blank_tool_call_id() {
        let session_id = SessionId::new("openai-blank-tool-id").unwrap();
        let response = parse_openai_chat_response(
            &session_id,
            r#"{"choices":[{"message":{"content":null,"tool_calls":[{"id":"","type":"function","function":{"name":"Read","arguments":"{\"path\":\"README.md\"}"}}]},"finish_reason":"tool_calls"}]}"#,
        )
        .unwrap();
        let message = response
            .events
            .into_iter()
            .find_map(|event| match event {
                QueryEvent::Message { message } => Some(message),
                _ => None,
            })
            .expect("tool call response should contain an assistant message");
        let ContentBlock::ToolUse { id, .. } = &message.content[0] else {
            panic!("expected a canonical tool-use block");
        };
        assert!(!id.as_str().is_empty());
        assert!(id.as_str().starts_with("call_poem_"));
    }

    #[test]
    fn test_openai_stream_rejects_blank_tool_call_name() {
        let mut events = Vec::new();
        let mut accumulator = OpenAiStreamAccumulator::default();
        let mut usage = Usage::default();
        let mut stop_reason = None;
        let mut buffer = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_blank\",\"function\":{\"name\":\"\",\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"README.md\\\"}\"}}]},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        )
        .to_string();

        process_openai_sse_buffer(
            &mut buffer,
            true,
            &mut events,
            &mut accumulator,
            &mut usage,
            &mut stop_reason,
        );

        let error = accumulator.into_content_blocks().unwrap_err();
        assert!(matches!(error, ApiError::Parse { .. }));
        assert!(error.to_string().contains("function.name"));
        assert_eq!(stop_reason, Some("tool_use".to_string()));
    }

    #[test]
    fn test_parse_openai_chat_response_rejects_blank_tool_call_name() {
        let session_id = SessionId::new("openai-blank-tool-name").unwrap();
        let error = parse_openai_chat_response(
            &session_id,
            r#"{"id":"chatcmpl_1","model":"gpt-test","choices":[{"message":{"content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"","arguments":"{\"path\":\"README.md\"}"}}]},"finish_reason":"tool_calls"}]}"#,
        )
        .unwrap_err();
        assert!(matches!(error, ApiError::Parse { .. }));
        assert!(error.to_string().contains("function.name"));
    }

    #[test]
    fn test_parse_openai_chat_response_rejects_invalid_tool_arguments() {
        let session_id = SessionId::new("openai-invalid-tool-arguments").unwrap();
        let error = parse_openai_chat_response(
            &session_id,
            r#"{"choices":[{"message":{"tool_calls":[{"id":"call_1","type":"function","function":{"name":"Read","arguments":"not-json"}}]} ,"finish_reason":"tool_calls"}]}"#,
        )
        .unwrap_err();
        assert!(matches!(error, ApiError::Parse { .. }));
        assert_eq!(error.error_code(), "api.parse");
    }

    #[test]
    fn openai_no_argument_calls_normalize_explicit_empty_arguments_only() {
        for arguments in ["", " \n\t", "{}"] {
            let (_, name, input) =
                parse_openai_tool_call(0, "call_empty", Some("ListTools"), Some(arguments))
                    .unwrap();
            assert_eq!(name, "ListTools");
            assert_eq!(input, "{}");
        }
        for arguments in [None, Some("{"), Some("null"), Some("[]"), Some("not-json")] {
            assert!(parse_openai_tool_call(0, "call_bad", Some("Read"), arguments).is_err());
        }
    }

    #[test]
    fn openai_non_streaming_accepts_explicit_empty_tool_arguments() {
        let session = SessionId::new("empty-arguments").unwrap();
        let response = parse_openai_chat_response(&session, r#"{"choices":[{"message":{"tool_calls":[{"id":"call_empty","function":{"name":"ListTools","arguments":""}}]},"finish_reason":"tool_calls"}]}"#).unwrap();
        assert!(response.events.iter().any(|event| matches!(event,
            QueryEvent::Message { message } if matches!(message.content.as_slice(),
                [ContentBlock::ToolUse { input_json, .. }] if input_json == "{}"))));
    }

    #[test]
    fn openai_stream_waits_for_completion_before_normalizing_empty_arguments() {
        for arguments in [Some(""), Some(" \t"), None] {
            let mut accumulator = OpenAiStreamAccumulator::default();
            let mut events = Vec::new();
            let mut usage = Usage::default();
            let mut stop_reason = None;
            let mut function = serde_json::json!({"name":"ListTools"});
            if let Some(arguments) = arguments {
                function["arguments"] = arguments.into();
            }
            let chunk =
                serde_json::from_value(serde_json::json!({"choices":[{"delta":{"tool_calls":[{
                    "index":0,"id":"call_empty","function":function
                }]}}]}))
                .unwrap();
            accumulator.apply_chunk(chunk, &mut events, &mut usage, &mut stop_reason);
            assert!(
                !accumulator
                    .drain_stream_events()
                    .iter()
                    .any(|event| matches!(event, crate::ModelStreamEvent::ToolCallFinished { .. }))
            );
            let end = serde_json::from_value(
                serde_json::json!({"choices":[{"delta":{},"finish_reason":"tool_calls"}]}),
            )
            .unwrap();
            accumulator.apply_chunk(end, &mut events, &mut usage, &mut stop_reason);
            let completed = accumulator.drain_stream_events();
            if arguments.is_some() {
                assert!(
                    matches!(completed.as_slice(), [crate::ModelStreamEvent::ToolCallFinished {tool_use,..}] if tool_use.input_json == "{}")
                );
                assert!(accumulator.into_content_blocks().is_ok());
            } else {
                assert!(completed.is_empty());
                assert!(accumulator.into_content_blocks().is_err());
            }
        }
    }

    #[test]
    fn openai_request_rejects_invalid_tool_use_input_in_history() {
        let block = ContentBlock::ToolUse {
            id: ToolUseId::new("call_invalid_history").unwrap(),
            name: "Read".to_string(),
            input_json: "not-json".to_string(),
        };
        let error = openai_tool_call_from_content_block(&block).unwrap_err();
        assert!(matches!(error, ApiError::Parse { .. }));

        let scalar = ContentBlock::ToolUse {
            id: ToolUseId::new("call_scalar_history").unwrap(),
            name: "Read".to_string(),
            input_json: "[]".to_string(),
        };
        let error = openai_tool_call_from_content_block(&scalar).unwrap_err();
        assert!(matches!(error, ApiError::Parse { .. }));
        assert_eq!(error.error_code(), "api.parse");
    }

    #[test]
    fn test_build_openai_headers_matches_ts_provider_rules() {
        let mut config = RealProviderConfig {
            provider_name: "openai".to_string(),
            api_key: "test-key".to_string(),
            ..Default::default()
        };
        let headers = build_openai_headers(&config, None);
        assert_eq!(headers["authorization"], "Bearer test-key");

        config.provider_name = "azure".to_string();
        let headers = build_openai_headers(&config, None);
        assert_eq!(headers["api-key"], "test-key");
        assert!(!headers.contains_key("authorization"));

        config.api_key = "bearer: azure-token".to_string();
        let headers = build_openai_headers(&config, None);
        assert_eq!(headers["authorization"], "Bearer azure-token");
        assert!(!headers.contains_key("api-key"));

        config.provider_name = "google".to_string();
        config.api_key = "bearer: google-token".to_string();
        let headers = build_openai_headers(&config, None);
        assert_eq!(headers["authorization"], "Bearer google-token");

        config.provider_name = "alibaba".to_string();
        config.api_key = "test-key".to_string();
        let headers = build_openai_headers(&config, None);
        assert_eq!(headers["authorization"], "Bearer test-key");
        assert_eq!(headers["x-dashscope-sse"], "enable");

        config.provider_name = "baidu".to_string();
        config.api_key = "baidu-token".to_string();
        let headers = build_openai_headers(&config, None);
        assert_eq!(headers["authorization"], "Bearer baidu-token");
        assert_eq!(headers["x-appid"], "poemai");

        config.provider_name = "minimax".to_string();
        config.api_key = "minimax-key".to_string();
        let headers = build_openai_headers(&config, None);
        assert_eq!(headers["authorization"], "Bearer minimax-key");
    }

    #[test]
    fn test_default_base_url_for_provider() {
        assert_eq!(
            default_base_url_for_provider("openai"),
            "https://api.openai.com"
        );
        assert_eq!(
            default_base_url_for_provider("deepseek"),
            "https://api.deepseek.com"
        );
        assert_eq!(
            default_base_url_for_provider("moonshot"),
            "https://api.moonshot.cn"
        );
        assert_eq!(
            default_base_url_for_provider("baidu"),
            "https://aip.baidubce.com/rpc/2.0/ai_custom/v1/wenxinworkshop/chat"
        );
        assert_eq!(
            default_base_url_for_provider("minimax"),
            "https://api.minimax.chat"
        );
        assert_eq!(
            default_base_url_for_provider("alibaba"),
            "https://dashscope.aliyuncs.com/compatible-mode"
        );
    }

    #[test]
    fn test_with_provider_defaults_resolves_base_url() {
        let config = RealProviderConfig {
            provider_name: "baidu".to_string(),
            base_url: String::new(),
            ..Default::default()
        };
        let resolved = config.with_provider_defaults();
        assert_eq!(
            resolved.base_url,
            "https://aip.baidubce.com/rpc/2.0/ai_custom/v1/wenxinworkshop/chat"
        );

        let config = RealProviderConfig {
            provider_name: "minimax".to_string(),
            base_url: String::new(),
            ..Default::default()
        };
        let resolved = config.with_provider_defaults();
        assert_eq!(resolved.base_url, "https://api.minimax.chat");
    }

    #[test]
    fn azure_and_foundry_placeholder_endpoints_fail_closed() {
        for provider_name in ["azure", "foundry"] {
            let config = RealProviderConfig {
                provider_name: provider_name.to_string(),
                base_url: String::new(),
                ..Default::default()
            }
            .with_provider_defaults();

            let error = RealModelProvider::new(config).unwrap_err();
            assert!(matches!(
                error,
                ApiError::InvalidRequest { reason }
                    if reason.contains("base_url")
            ));
        }
    }

    #[test]
    fn test_bedrock_provider_builds_sigv4_invoke_model_request() {
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "bedrock".to_string(),
            base_url: "https://bedrock-runtime.us-east-1.amazonaws.com".to_string(),
            api_key: "AKID:SECRET".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("bedrock-provider").unwrap(),
            "anthropic.claude-3/sonnet:1",
            vec![Message::text(MessageRole::User, "hello bedrock")],
        )
        .unwrap()
        .with_stream(false)
        .with_trace_context(
            crate::RequestTraceContext::new(
                "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
                "vendor=value",
            )
            .unwrap(),
        );
        let credentials = cloud_auth::AwsCredentials {
            access_key_id: "AKID".to_string(),
            secret_access_key: "SECRET".to_string(),
            session_token: None,
        };

        let (url, headers, body) = provider
            .build_bedrock_invoke_request_parts(&request, &credentials)
            .unwrap();

        assert!(provider.uses_bedrock_runtime());
        assert_eq!(
            url,
            "https://bedrock-runtime.us-east-1.amazonaws.com/model/anthropic.claude-3%2Fsonnet%3A1/invoke"
        );
        assert_eq!(headers["host"], "bedrock-runtime.us-east-1.amazonaws.com");
        assert!(headers.contains_key("authorization"));
        assert!(headers.contains_key("x-amz-date"));
        assert_eq!(
            headers["traceparent"],
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"
        );
        assert_eq!(headers["tracestate"], "vendor=value");
        assert!(
            headers["authorization"]
                .to_str()
                .unwrap()
                .contains("traceparent")
        );
        assert_eq!(headers["x-amz-content-sha256"].to_str().unwrap().len(), 64);
        assert_eq!(body.model, "anthropic.claude-3/sonnet:1");
        assert_eq!(body.stream, Some(false));
    }

    #[test]
    fn test_bedrock_stream_request_uses_invoke_with_response_stream_endpoint() {
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "bedrock".to_string(),
            base_url: "https://bedrock-runtime.us-east-1.amazonaws.com".to_string(),
            api_key: "AKID:SECRET".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("bedrock-streaming").unwrap(),
            "anthropic.claude-3-sonnet",
            vec![Message::text(MessageRole::User, "hello bedrock")],
        )
        .unwrap()
        .with_stream(true);
        let credentials = cloud_auth::AwsCredentials {
            access_key_id: "AKID".to_string(),
            secret_access_key: "SECRET".to_string(),
            session_token: None,
        };
        let (url, headers, body_bytes) = provider
            .build_bedrock_stream_request_parts(&request, &credentials)
            .unwrap();
        assert!(url.contains("invoke-with-response-stream"));
        assert_eq!(
            headers["accept"].to_str().unwrap(),
            "application/vnd.amazon.eventstream"
        );
        assert!(body_bytes.windows(6).any(|w| w == b"stream"));
    }

    #[test]
    fn test_loopback_base_url_disables_proxy_only_for_local_hosts() {
        assert!(is_loopback_base_url("http://localhost:8080/v1/messages"));
        assert!(is_loopback_base_url("http://127.0.0.1:8080/v1/messages"));
        assert!(is_loopback_base_url("http://[::1]:8080/v1/messages"));
        assert!(!is_loopback_base_url("https://api.anthropic.com"));
        assert!(!is_loopback_base_url(
            "http://192.168.1.20:8080/v1/messages"
        ));
    }

    #[test]
    fn test_http_provider_applies_proxy_for_remote_base_urls() {
        let error = RealModelProvider::new(RealProviderConfig {
            base_url: "https://api.anthropic.com".to_string(),
            proxy_url: Some("not a proxy url".to_string()),
            ..Default::default()
        })
        .unwrap_err();

        assert!(error.to_string().contains("HTTP proxy"));
    }

    #[test]
    fn test_http_provider_ignores_proxy_for_loopback_base_urls_like_ts_local_compat() {
        let provider = RealModelProvider::new(RealProviderConfig {
            base_url: "http://127.0.0.1:8080".to_string(),
            proxy_url: Some("not a proxy url".to_string()),
            ..Default::default()
        })
        .unwrap();

        assert_eq!(
            provider.messages_endpoint(),
            "http://127.0.0.1:8080/v1/messages"
        );
    }

    #[test]
    fn test_build_request_with_system() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("test").unwrap(),
            "claude-sonnet-4-20250514",
            vec![
                Message::text(MessageRole::System, "You are helpful."),
                Message::text(MessageRole::User, "Hello"),
            ],
        )
        .unwrap();
        let body = provider.build_request(&request);
        assert_eq!(body.system, Some("You are helpful.".to_string()));
        assert_eq!(body.messages.len(), 1);
        assert_eq!(body.messages[0].role, "user");
    }

    #[test]
    fn test_build_request_includes_tools_and_defer_loading() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("test-tools").unwrap(),
            "claude-sonnet-4-20250514",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap()
        .with_tools(vec![
            crate::ToolDefinition::new("Read", "Read files", r#"{"type":"object"}"#),
            crate::ToolDefinition::new("WebFetch", "Fetch URLs", r#"{"type":"object"}"#)
                .with_defer_loading(true),
        ]);

        let body = provider.build_request(&request);
        let tools = body.tools.expect("tools should be serialized");
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0]["name"], "Read");
        assert!(tools[0].get("defer_loading").is_none());
        assert_eq!(tools[1]["name"], "WebFetch");
        assert!(tools[1].get("defer_loading").is_none());
        assert_eq!(tools[1]["input_schema"]["type"], "object");
        let mut searchable = request.clone();
        searchable
            .extra_anthropic_tools
            .push(serde_json::json!({"type":"tool_search_regex_20251119","name":"tool_search"}));
        let searchable_tools = provider.build_request(&searchable).tools.unwrap();
        assert_eq!(searchable_tools[1]["defer_loading"], true);
    }

    #[test]
    fn test_build_request_serializes_resolved_effort_like_ts_provider() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let max_on_sonnet = ModelRequest::new(
            SessionId::new("test-provider-effort-max").unwrap(),
            "claude-sonnet-4-20250514",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap()
        .with_effort(ModelEffort::Level("max".to_string()));
        let numeric = ModelRequest::new(
            SessionId::new("test-provider-effort-numeric").unwrap(),
            "claude-opus-4-6-20260101",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap()
        .with_effort(ModelEffort::Numeric(85));

        let max_body = provider.build_request(&max_on_sonnet);
        let numeric_body = provider.build_request(&numeric);

        assert_eq!(max_body.effort, Some(serde_json::json!("high")));
        assert_eq!(numeric_body.effort, Some(serde_json::json!(85)));
    }

    #[test]
    fn test_build_request_includes_output_config_and_metadata_like_ts_query_haiku() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("test-rename-query-haiku").unwrap(),
            "claude-sonnet-4-20250514",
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

        let body = provider.build_request(&request);

        assert_eq!(body.stream, Some(false));
        let output_config = body
            .output_config
            .expect("output_config should be serialized");
        assert_eq!(output_config["format"]["type"], "json_schema");
        assert_eq!(
            output_config["format"]["schema"]["properties"]["name"]["type"],
            "string"
        );
        let metadata = body.metadata.expect("metadata should be serialized");
        assert_eq!(metadata["query_source"], "rename_generate_name");
        assert_eq!(metadata["is_non_interactive"], false);
        assert_eq!(metadata["has_append_system_prompt"], false);
        assert_eq!(metadata["mcp_tools"], serde_json::json!([]));
    }

    #[test]
    fn test_build_headers_omits_structured_output_beta_without_output_format() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("test-headers-no-output-format").unwrap(),
            "claude-sonnet-4-20250514",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap();

        let headers = provider.build_headers(&request);

        assert!(headers.get("poemai-beta").is_none());
    }

    #[test]
    fn fast_mode_serializes_speed_and_latches_beta_header_per_session() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("provider-fast-wire-session").unwrap();
        let fast_request = ModelRequest::new(
            session_id.clone(),
            "claude-opus-4-6",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap()
        .with_fast_mode(true);

        let fast_body = provider.build_request(&fast_request);
        let fast_headers = provider.build_headers(&fast_request);
        assert_eq!(fast_body.speed, Some("fast"));
        assert_eq!(
            fast_headers["poemai-beta"].to_str().unwrap(),
            FAST_MODE_BETA_HEADER
        );

        let standard_request = ModelRequest::new(
            session_id,
            "claude-opus-4-6",
            vec![Message::text(MessageRole::User, "Again")],
        )
        .unwrap();
        let standard_body = provider.build_request(&standard_request);
        let standard_headers = provider.build_headers(&standard_request);
        assert_eq!(standard_body.speed, None);
        assert_eq!(
            standard_headers["poemai-beta"].to_str().unwrap(),
            FAST_MODE_BETA_HEADER
        );
    }

    #[test]
    fn fast_mode_speed_is_not_serialized_for_unsupported_provider_transport() {
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "bedrock".to_string(),
            ..RealProviderConfig::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("provider-fast-bedrock").unwrap(),
            "claude-opus-4-6",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap()
        .with_fast_mode(true);

        assert_eq!(provider.build_request(&request).speed, None);
    }

    #[test]
    fn provider_headers_propagate_validated_w3c_trace_context() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config.clone()).unwrap();
        let trace_context = crate::RequestTraceContext::new(
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "vendor=value",
        )
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("test-trace-headers").unwrap(),
            "claude-sonnet-4-20250514",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap()
        .with_trace_context(trace_context.clone());

        let anthropic_headers = provider.build_headers(&request);
        assert_eq!(
            anthropic_headers["traceparent"],
            trace_context.traceparent()
        );
        assert_eq!(anthropic_headers["tracestate"], "vendor=value");

        let openai_headers = build_openai_headers(&config, Some(&trace_context));
        assert_eq!(openai_headers["traceparent"], trace_context.traceparent());
        assert_eq!(openai_headers["tracestate"], "vendor=value");
    }

    #[test]
    fn test_build_headers_adds_structured_output_beta_like_ts_query_haiku() {
        let mut config = RealProviderConfig::default();
        config
            .extra_headers
            .insert("poemai-beta".to_string(), "poem-code-20250219".to_string());
        let provider = RealModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("test-headers-output-format").unwrap(),
            "claude-sonnet-4-20250514",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap()
        .with_output_format_json(r#"{"type":"json_schema","schema":{"type":"object"}}"#);

        let headers = provider.build_headers(&request);
        let beta_header = headers.get("poemai-beta").unwrap().to_str().unwrap();

        assert_eq!(
            beta_header,
            "poem-code-20250219,structured-outputs-2025-12-15"
        );
    }

    #[test]
    fn test_build_headers_deduplicates_structured_output_beta() {
        let mut config = RealProviderConfig::default();
        config.extra_headers.insert(
            "poemai-beta".to_string(),
            "poem-code-20250219,structured-outputs-2025-12-15".to_string(),
        );
        let provider = RealModelProvider::new(config).unwrap();
        let request = ModelRequest::new(
            SessionId::new("test-headers-output-format-dedupe").unwrap(),
            "claude-sonnet-4-20250514",
            vec![Message::text(MessageRole::User, "Hello")],
        )
        .unwrap()
        .with_output_format_json(r#"{"type":"json_schema","schema":{"type":"object"}}"#);

        let headers = provider.build_headers(&request);
        let beta_header = headers.get("poemai-beta").unwrap().to_str().unwrap();

        assert_eq!(
            beta_header,
            "poem-code-20250219,structured-outputs-2025-12-15"
        );
    }

    #[test]
    fn test_build_content_value_single_text() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let blocks = vec![ContentBlock::Text {
            text: "hello".to_string(),
        }];
        let value = provider.build_content_value(&blocks);
        assert_eq!(value, serde_json::Value::String("hello".to_string()));
    }

    #[test]
    fn test_build_content_value_tool_use() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let blocks = vec![ContentBlock::ToolUse {
            id: ToolUseId::new("tool-1").unwrap(),
            name: "read_file".to_string(),
            input_json: r#"{"path":"/tmp/test"}"#.to_string(),
        }];
        let value = provider.build_content_value(&blocks);
        assert!(value.is_array());
        let arr = value.as_array().unwrap();
        assert_eq!(arr[0]["type"], "tool_use");
        assert_eq!(arr[0]["name"], "read_file");
    }

    #[test]
    fn test_build_content_value_tool_result_blocks_with_tool_reference() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let blocks = vec![ContentBlock::ToolResultBlocks {
            tool_use_id: ToolUseId::new("tool-search").unwrap(),
            content: vec![poem_protocol::ToolResultContentBlock::ToolReference {
                tool_name: "Read".to_string(),
            }],
            is_error: false,
        }];
        let value = provider.build_content_value(&blocks);
        let arr = value.as_array().unwrap();
        assert_eq!(arr[0]["type"], "tool_result");
        assert_eq!(arr[0]["tool_use_id"], "tool-search");
        assert_eq!(arr[0]["content"][0]["type"], "tool_reference");
        assert_eq!(arr[0]["content"][0]["tool_name"], "Read");
        assert_eq!(arr[0]["is_error"], false);
    }

    #[test]
    fn test_build_content_value_tool_result_blocks_with_text_and_image() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let blocks = vec![ContentBlock::ToolResultBlocks {
            tool_use_id: ToolUseId::new("tool-read").unwrap(),
            content: vec![
                poem_protocol::ToolResultContentBlock::Text {
                    text: "cell text".to_string(),
                },
                poem_protocol::ToolResultContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "YWJj".to_string(),
                },
            ],
            is_error: false,
        }];
        let value = provider.build_content_value(&blocks);
        let arr = value.as_array().unwrap();
        assert_eq!(arr[0]["type"], "tool_result");
        assert_eq!(arr[0]["content"][0]["type"], "text");
        assert_eq!(arr[0]["content"][0]["text"], "cell text");
        assert_eq!(arr[0]["content"][1]["type"], "image");
        assert_eq!(arr[0]["content"][1]["source"]["type"], "base64");
        assert_eq!(arr[0]["content"][1]["source"]["media_type"], "image/png");
        assert_eq!(arr[0]["content"][1]["source"]["data"], "YWJj");
    }

    #[test]
    fn test_build_content_value_error_tool_result_blocks_strips_non_text_like_ts() {
        let config = RealProviderConfig::default();
        let provider = RealModelProvider::new(config).unwrap();
        let blocks = vec![ContentBlock::ToolResultBlocks {
            tool_use_id: ToolUseId::new("tool-read-error").unwrap(),
            content: vec![
                poem_protocol::ToolResultContentBlock::Text {
                    text: "read failed".to_string(),
                },
                poem_protocol::ToolResultContentBlock::Image {
                    media_type: "image/png".to_string(),
                    data: "YWJj".to_string(),
                },
                poem_protocol::ToolResultContentBlock::ToolReference {
                    tool_name: "Read".to_string(),
                },
            ],
            is_error: true,
        }];
        let value = provider.build_content_value(&blocks);
        let arr = value.as_array().unwrap();

        assert_eq!(arr[0]["type"], "tool_result");
        assert_eq!(arr[0]["tool_use_id"], "tool-read-error");
        assert_eq!(arr[0]["is_error"], true);
        assert_eq!(
            arr[0]["content"],
            serde_json::json!([
                {
                    "type": "text",
                    "text": "read failed"
                }
            ])
        );
    }

    #[test]
    fn test_classify_http_status() {
        let err = classify_http_status(
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"Invalid API key"}}"#,
            None,
        );
        assert!(matches!(err, ApiError::InvalidRequest { .. }));

        let err = classify_http_status(429, "rate limited", Some("30"));
        assert!(matches!(
            err,
            ApiError::RateLimit {
                retry_after_seconds: Some(30),
                ..
            }
        ));

        let err = classify_http_status(500, "internal error", None);
        assert!(matches!(err, ApiError::ProviderUnavailable { .. }));

        let err = classify_http_status(
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"prompt is too long"}}"#,
            None,
        );
        assert!(matches!(err, ApiError::PromptTooLong { .. }));

        let err = classify_http_status(
            404,
            r#"{"error":{"message":"Model \"gpt-5.6-luna\" is not supported by any configured account in this group","type":"model_not_found"}}"#,
            None,
        );
        assert!(matches!(err, ApiError::InvalidRequest { .. }));
        assert!(!err.is_retryable());
        assert!(err.to_string().contains("账户或账户组不支持"));

        let err = classify_http_status(404, "missing endpoint", None);
        assert!(matches!(err, ApiError::InvalidRequest { .. }));
        assert!(!err.is_retryable());
    }

    #[test]
    fn test_classify_http_status_extracts_nested_anthropic_error() {
        let err = classify_http_status(
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens: 4096 is too high"}}"#,
            None,
        );
        assert!(matches!(err, ApiError::MaxOutputTokens { .. }));
        assert!(err.to_string().contains("invalid_request_error"));
        assert!(err.to_string().contains("max_tokens"));
    }

    #[test]
    fn test_forbidden_protocol_dispatch_is_not_reported_as_bad_credentials() {
        let error = classify_http_status(
            403,
            r#"{"error":{"type":"permission_error","message":"This group does not allow /v1/messages dispatch"}}"#,
            None,
        );
        assert!(matches!(error, ApiError::InvalidRequest { .. }));
        assert!(!error.is_retryable());
        let text = error.to_string();
        assert!(text.contains("403"));
        assert!(text.contains("permission_error"));
        assert!(text.contains("/v1/messages dispatch"));
        assert!(!text.contains("Authentication failed") && !text.contains("身份验证失败"));
    }

    #[test]
    fn test_merge_stream_usage_treats_message_delta_as_cumulative() {
        let mut usage = Usage::default();
        merge_stream_usage(
            &mut usage,
            &AnthropicUsage {
                input_tokens: Some(100),
                output_tokens: Some(0),
                cache_creation_input_tokens: Some(10),
                cache_read_input_tokens: Some(5),
            },
        );
        merge_stream_usage(
            &mut usage,
            &AnthropicUsage {
                input_tokens: None,
                output_tokens: Some(7),
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
            },
        );
        merge_stream_usage(
            &mut usage,
            &AnthropicUsage {
                input_tokens: None,
                output_tokens: Some(11),
                cache_creation_input_tokens: None,
                cache_read_input_tokens: None,
            },
        );

        assert_eq!(usage.input_tokens, 100);
        assert_eq!(usage.output_tokens, 11);
        assert_eq!(usage.cache_creation_tokens, 10);
        assert_eq!(usage.cache_read_tokens, 5);
    }

    #[test]
    fn test_parse_non_stream_response_returns_assistant_message_like_query_haiku() {
        let session_id = SessionId::new("rename_generate_name").unwrap();
        let response = parse_non_stream_response(
            &session_id,
            r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"{\"name\":\"fix-login-bug\"}"}],"model":"claude-haiku-4-5-20251001","stop_reason":"end_turn","usage":{"input_tokens":17,"output_tokens":8,"cache_creation_input_tokens":3,"cache_read_input_tokens":2}}"#,
        )
        .unwrap();

        assert_eq!(response.stop_reason, Some("end_turn".to_string()));
        assert_eq!(response.usage.input_tokens, 17);
        assert_eq!(response.usage.output_tokens, 8);
        assert_eq!(response.usage.cache_creation_tokens, 3);
        assert_eq!(response.usage.cache_read_tokens, 2);
        assert!(matches!(
            response.events.first(),
            Some(QueryEvent::Started { session_id: started }) if started == &session_id
        ));
        assert!(matches!(
            response.events.get(1),
            Some(QueryEvent::Message { message })
                if message.role == MessageRole::Assistant
                    && message.text_content() == r#"{"name":"fix-login-bug"}"#
        ));
        assert!(matches!(
            response.events.get(2),
            Some(QueryEvent::Usage {
                input_tokens: 17,
                output_tokens: 8
            })
        ));
        assert!(matches!(
            response.events.last(),
            Some(QueryEvent::Finished { session_id: finished }) if finished == &session_id
        ));
    }

    #[test]
    fn test_parse_non_stream_response_preserves_tool_use_block() {
        let session_id = SessionId::new("non-stream-tool").unwrap();
        let response = parse_non_stream_response(
            &session_id,
            r#"{"id":"msg_2","type":"message","role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{"file_path":"README.md"}}],"model":"claude-sonnet-4-20250514","stop_reason":"tool_use","usage":{"input_tokens":11,"output_tokens":5}}"#,
        )
        .unwrap();

        assert_eq!(response.stop_reason, Some("tool_use".to_string()));
        let message = response
            .events
            .iter()
            .find_map(|event| match event {
                QueryEvent::Message { message } => Some(message),
                _ => None,
            })
            .expect("assistant message should be present");
        match &message.content[0] {
            ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => {
                assert_eq!(id.as_str(), "toolu_1");
                assert_eq!(name, "Read");
                assert_eq!(input_json, r#"{"file_path":"README.md"}"#);
            }
            other => panic!("expected tool_use content block, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_stream_message_async_handles_non_stream_response_like_query_haiku() {
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/messages"))
            .and(wiremock::matchers::header("x-api-key", "test-key"))
            .and(wiremock::matchers::header(
                "poemai-beta",
                "structured-outputs-2025-12-15",
            ))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"id":"msg_rename","type":"message","role":"assistant","content":[{"type":"text","text":"{\"name\":\"fix-tests\"}"}],"model":"claude-haiku-4-5-20251001","stop_reason":"end_turn","usage":{"input_tokens":23,"output_tokens":7}}"#,
            ))
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            base_url: mock_server.uri(),
            api_key: "test-key".to_string(),
            model: "claude-haiku-4-5-20251001".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("rename_generate_name").unwrap(),
            "claude-haiku-4-5-20251001",
            vec![Message::text(MessageRole::User, "User: tests fail")],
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

        let response = provider.stream_message_async(request).await.unwrap();

        assert_eq!(response.stop_reason, Some("end_turn".to_string()));
        assert_eq!(response.usage.input_tokens, 23);
        assert_eq!(response.usage.output_tokens, 7);
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.role == MessageRole::Assistant
                    && message.text_content() == r#"{"name":"fix-tests"}"#
        )));
    }

    #[tokio::test]
    async fn test_stream_message_async_accepts_complete_messages_endpoint_like_ts() {
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/messages"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"id":"msg_endpoint","type":"message","role":"assistant","content":[{"type":"text","text":"ok"}],"model":"claude-sonnet-4-20250514","stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":1}}"#,
            ))
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            base_url: format!("{}/v1/messages", mock_server.uri()),
            api_key: "test-key".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("complete_messages_endpoint").unwrap(),
            "claude-sonnet-4-20250514",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_stream(false);

        let response = provider.stream_message_async(request).await.unwrap();

        assert_eq!(response.stop_reason, Some("end_turn".to_string()));
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.role == MessageRole::Assistant && message.text_content() == "ok"
        )));
    }

    #[tokio::test]
    async fn anthropic_stream_callback_only_receives_events_created_by_current_frame() {
        let mock_server = wiremock::MockServer::start().await;
        let sse = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_callback\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-test\",\"stop_reason\":null,\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
            "data: {\"type\":\"ping\"}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/messages"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            base_url: mock_server.uri(),
            api_key: "test-key".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("callback-no-duplicates").unwrap(),
            "claude-test",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        let mut callback_events = Vec::new();
        let mut callback: crate::ModelEventCallback<'_> =
            Box::new(|event| callback_events.push(event.clone()));

        let response = provider
            .stream_message_async_with_callback(request, Some(&mut callback))
            .await
            .unwrap();
        drop(callback);

        assert_eq!(
            callback_events,
            vec![crate::ModelStreamEvent::Query(QueryEvent::AssistantDelta {
                text: "hello".to_string()
            })]
        );
        assert!(
            response
                .events
                .iter()
                .any(|event| matches!(event, QueryEvent::Finished { .. }))
        );
    }

    #[tokio::test]
    async fn anthropic_stream_callback_emits_complete_tool_lifecycle() {
        let mock_server = wiremock::MockServer::start().await;
        let sse = concat!(
            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_tool_callback\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"claude-test\",\"stop_reason\":null,\"usage\":{\"input_tokens\":2,\"output_tokens\":0}}}\n\n",
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_callback_1\",\"name\":\"Read\",\"input\":{}}}\n\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"file_path\\\":\\\"Cargo.toml\\\"}\"}}\n\n",
            "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":1}}\n\n",
            "data: {\"type\":\"message_stop\"}\n\n"
        );
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/messages"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(sse),
            )
            .expect(1)
            .mount(&mock_server)
            .await;
        let provider = RealModelProvider::new(RealProviderConfig {
            base_url: mock_server.uri(),
            api_key: "test-key".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("anthropic-tool-callback").unwrap(),
            "claude-test",
            vec![Message::text(MessageRole::User, "read")],
        )
        .unwrap();
        let mut callback_events = Vec::new();
        let mut callback: crate::ModelEventCallback<'_> =
            Box::new(|event| callback_events.push(event.clone()));

        let response = provider
            .stream_message_async_with_callback(request, Some(&mut callback))
            .await
            .unwrap();
        drop(callback);

        assert!(matches!(
            callback_events.as_slice(),
            [
                crate::ModelStreamEvent::ToolCallStarted { index: 0, .. },
                crate::ModelStreamEvent::ToolCallInputDelta { index: 0, .. },
                crate::ModelStreamEvent::ToolCallFinished { index: 0, tool_use }
            ] if tool_use.name == "Read"
                && tool_use.input_json == r#"{"file_path":"Cargo.toml"}"#
        ));
        assert_eq!(response.stop_reason.as_deref(), Some("tool_use"));
    }

    #[tokio::test]
    async fn test_stream_message_async_uses_openai_chat_completions_when_provider_is_openai_like_ts()
     {
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/chat/completions"))
            .and(wiremock::matchers::header("authorization", "Bearer test-key"))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "model": "gpt-test",
                "messages": [
                    {
                        "role": "user",
                        "content": "hello"
                    }
                ],
                "max_tokens": 16384,
                "stream": false
            })))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"id":"chatcmpl_1","model":"gpt-test","choices":[{"message":{"content":"openai ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#,
            ))
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".to_string(),
            base_url: mock_server.uri(),
            api_key: "test-key".to_string(),
            model: "gpt-test".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("openai-provider").unwrap(),
            "gpt-test",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_stream(false);

        let response = provider.stream_message_async(request).await.unwrap();

        assert_eq!(response.stop_reason, Some("stop".to_string()));
        assert_eq!(response.usage.input_tokens, 3);
        assert_eq!(response.usage.output_tokens, 2);
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.role == MessageRole::Assistant && message.text_content() == "openai ok"
        )));
    }

    #[tokio::test]
    async fn test_stream_message_async_supports_openai_chat_completions_streaming() {
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/chat/completions"))
            .and(wiremock::matchers::body_json(serde_json::json!({
                "model": "gpt-test",
                "messages": [
                    {
                        "role": "user",
                        "content": "hello"
                    }
                ],
                "max_tokens": 16384,
                "stream": true
            })))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"stream \"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":4,\"completion_tokens\":2}}\n\n",
                        "data: [DONE]\n\n"
                    )),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".to_string(),
            base_url: mock_server.uri(),
            api_key: "test-key".to_string(),
            model: "gpt-test".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("openai-stream-provider").unwrap(),
            "gpt-test",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_stream(true);

        let mut callback_events = Vec::new();
        let mut callback: crate::ModelEventCallback<'_> =
            Box::new(|event| callback_events.push(event.clone()));
        let response = provider
            .stream_message_async_with_callback(request, Some(&mut callback))
            .await
            .unwrap();
        drop(callback);

        assert_eq!(response.stop_reason, Some("stop".to_string()));
        assert_eq!(response.usage.input_tokens, 4);
        assert_eq!(response.usage.output_tokens, 2);
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::AssistantDelta { text } if text == "stream "
        )));
        assert!(callback_events.iter().any(|event| matches!(
            event,
            crate::ModelStreamEvent::Query(QueryEvent::AssistantDelta { text })
                if text == "stream "
        )));
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.role == MessageRole::Assistant && message.text_content() == "stream ok"
        )));
    }

    #[test]
    fn test_stream_event_preserves_indexed_content_block_order() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("test").unwrap();
        let mut events = Vec::new();
        let mut blocks = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason = None;

        provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockStart {
                index: 0,
                content_block: AnthropicContentBlock::ToolUse {
                    id: "toolu_1".to_string(),
                    name: "Read".to_string(),
                    input: serde_json::json!({}),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockStart {
                index: 1,
                content_block: AnthropicContentBlock::Text {
                    text: String::new(),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockDelta {
                index: 1,
                delta: AnthropicDelta::TextDelta {
                    text: "after tool".to_string(),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockDelta {
                index: 0,
                delta: AnthropicDelta::InputJsonDelta {
                    partial_json: r#"{"path":"README.md"}"#.to_string(),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );

        let content_blocks: Vec<ContentBlock> = blocks
            .into_iter()
            .flatten()
            .filter_map(StreamContentBlock::into_content_block)
            .collect();

        assert_eq!(content_blocks.len(), 2);
        match &content_blocks[0] {
            ContentBlock::ToolUse {
                id,
                name,
                input_json,
            } => {
                assert_eq!(id.as_str(), "toolu_1");
                assert_eq!(name, "Read");
                assert_eq!(input_json, r#"{"path":"README.md"}"#);
            }
            other => panic!("expected tool_use block first, got {other:?}"),
        }
        assert_eq!(
            content_blocks[1],
            ContentBlock::Text {
                text: "after tool".to_string()
            }
        );
    }

    #[test]
    fn test_anthropic_tool_stream_emits_validated_lifecycle_events() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("anthropic-tool-stream").unwrap();
        let mut events = Vec::new();
        let mut blocks = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason = None;

        let started = provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockStart {
                index: 2,
                content_block: AnthropicContentBlock::ToolUse {
                    id: "toolu_stream_1".to_string(),
                    name: "Read".to_string(),
                    input: serde_json::json!({}),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        let delta = provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockDelta {
                index: 2,
                delta: AnthropicDelta::InputJsonDelta {
                    partial_json: r#"{"file_path":"Cargo.toml"}"#.to_string(),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        let finished = provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockStop { index: 2 },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );

        assert!(matches!(
            started.as_slice(),
            [crate::ModelStreamEvent::ToolCallStarted { index: 2, id, name }]
                if id == "toolu_stream_1" && name == "Read"
        ));
        assert!(matches!(
            delta.as_slice(),
            [crate::ModelStreamEvent::ToolCallInputDelta { index: 2, partial_json }]
                if partial_json == r#"{"file_path":"Cargo.toml"}"#
        ));
        assert!(matches!(
            finished.as_slice(),
            [crate::ModelStreamEvent::ToolCallFinished { index: 2, tool_use }]
                if tool_use.id.as_str() == "toolu_stream_1"
                    && tool_use.name == "Read"
                    && tool_use.input_json == r#"{"file_path":"Cargo.toml"}"#
        ));
        assert!(events.is_empty());
    }

    #[test]
    fn test_anthropic_tool_stream_rejects_incomplete_json_without_fallback() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("anthropic-invalid-tool-stream").unwrap();
        let mut events = Vec::new();
        let mut blocks = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason = None;
        let _ = provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockStart {
                index: 0,
                content_block: AnthropicContentBlock::ToolUse {
                    id: "toolu_invalid".to_string(),
                    name: "Read".to_string(),
                    input: serde_json::json!({}),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        let _ = provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockDelta {
                index: 0,
                delta: AnthropicDelta::InputJsonDelta {
                    partial_json: r#"{"file_path":"#.to_string(),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        let finished = provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockStop { index: 0 },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );

        assert!(finished.is_empty());
        assert!(blocks[0].is_none());
        assert!(matches!(
            events.as_slice(),
            [QueryEvent::Error { error_type, .. }] if error_type == "invalid_tool_call_stream"
        ));
    }

    #[test]
    fn test_stream_event_records_stop_reason_and_final_thinking() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("test").unwrap();
        let mut events = Vec::new();
        let mut blocks = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason = None;

        provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockStart {
                index: 0,
                content_block: AnthropicContentBlock::Thinking {
                    thinking: String::new(),
                    signature: String::new(),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockDelta {
                index: 0,
                delta: AnthropicDelta::ThinkingDelta {
                    thinking: "consider".to_string(),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        provider.process_stream_event(
            AnthropicStreamEvent::MessageDelta {
                delta: AnthropicMessageDelta {
                    stop_reason: Some("tool_use".to_string()),
                    stop_sequence: None,
                },
                usage: Some(AnthropicUsage {
                    input_tokens: None,
                    output_tokens: Some(4),
                    cache_creation_input_tokens: None,
                    cache_read_input_tokens: None,
                }),
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );

        let content_blocks: Vec<ContentBlock> = blocks
            .into_iter()
            .flatten()
            .filter_map(StreamContentBlock::into_content_block)
            .collect();

        assert_eq!(stop_reason, Some("tool_use".to_string()));
        assert_eq!(usage.output_tokens, 4);
        assert_eq!(
            content_blocks,
            vec![ContentBlock::Thinking {
                thinking: "consider".to_string(),
                state: None
            }]
        );
        assert!(events.iter().any(|event| {
            matches!(
                event,
                QueryEvent::ThinkingDelta { thinking } if thinking == "consider"
            )
        }));
    }

    #[tokio::test]
    async fn streaming_callback_request_retries_transient_failure_before_output() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        // First attempt: transient 503 before any model event. Second: success.
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(503).set_body_string("busy"))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"},\"finish_reason\":null}]}\n\n",
                        "data: [DONE]\n\n"
                    )),
            )
            .expect(1)
            .mount(&server)
            .await;
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".into(),
            base_url: format!("{}/v1/chat/completions", server.uri()),
            api_key: "fixture-only".into(),
            model: "retry-model".into(),
            api_format: Some("openai".into()),
            max_retries: 2,
            retry_interval: Duration::from_millis(1),
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("stream-retry").unwrap(),
            "retry-model",
            vec![Message::text(MessageRole::User, "hi")],
        )
        .unwrap()
        .with_stream(true);
        let mut observed = Vec::new();
        let mut callback: crate::ModelEventCallback<'_> =
            Box::new(|event| observed.push(event.clone()));
        let response = provider
            .stream_message_async_with_callback(request, Some(&mut callback))
            .await
            .expect("second attempt should succeed");
        drop(callback);
        assert!(
            matches!(&observed[0], crate::ModelStreamEvent::Query(
            QueryEvent::Transition { reason, attempt: Some(1) }
        ) if reason.starts_with("api_retry:")),
            "retry must reach the live callback before output"
        );
        assert!(
            response
                .events
                .iter()
                .any(|e| matches!(e, QueryEvent::Transition { reason, .. } if reason.starts_with("api_retry:"))),
            "retry must be surfaced as a transition event"
        );
    }

    #[tokio::test]
    async fn streaming_retry_notices_survive_exhaustion_and_allow_cancellation() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
        for format in ["openai", "anthropic"] {
            for cancel_on_notice in [false, true] {
                let server = MockServer::start().await;
                Mock::given(method("POST"))
                    .respond_with(
                        ResponseTemplate::new(503)
                            .set_body_string("Service temporarily unavailable"),
                    )
                    .expect(if cancel_on_notice { 1 } else { 3 })
                    .mount(&server)
                    .await;
                let provider = RealModelProvider::new(RealProviderConfig {
                    provider_name: format.into(),
                    base_url: server.uri(),
                    api_key: "fixture-only".into(),
                    model: "retry-model".into(),
                    api_format: Some(format.into()),
                    max_retries: 2,
                    retry_interval: if cancel_on_notice {
                        Duration::from_secs(60)
                    } else {
                        Duration::from_millis(1)
                    },
                    ..Default::default()
                })
                .unwrap();
                let token = crate::ApiCancellationToken::new();
                let request = ModelRequest::new(
                    SessionId::generated(),
                    "retry-model",
                    vec![Message::text(MessageRole::User, "hi")],
                )
                .unwrap()
                .with_stream(true)
                .with_cancellation_token(token.clone());
                let mut attempts = Vec::new();
                let mut callback: crate::ModelEventCallback<'_> = Box::new(|event| {
                    if let crate::ModelStreamEvent::Query(QueryEvent::Transition {
                        reason,
                        attempt,
                    }) = event
                        && reason.starts_with("api_retry:")
                    {
                        attempts.push(*attempt);
                        if cancel_on_notice {
                            token.cancel();
                        }
                    }
                });
                let result = tokio::time::timeout(
                    Duration::from_secs(2),
                    provider.stream_message_async_with_callback(request, Some(&mut callback)),
                )
                .await
                .expect("retry diagnostics and cancellation must not wait for backoff");
                drop(callback);
                if cancel_on_notice {
                    assert!(matches!(result, Err(ApiError::Cancelled)));
                    assert_eq!(attempts, [Some(1)]);
                } else {
                    assert!(matches!(result, Err(ApiError::ProviderUnavailable { .. })));
                    assert_eq!(attempts, [Some(1), Some(2)]);
                }
            }
        }
    }

    #[tokio::test]
    async fn streaming_callback_request_does_not_retry_permanent_errors() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        // HTTP 400 is permanent: exactly one attempt must be made.
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(400).set_body_string("bad request"))
            .expect(1)
            .mount(&server)
            .await;
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".into(),
            base_url: format!("{}/v1/chat/completions", server.uri()),
            api_key: "fixture-only".into(),
            model: "retry-model".into(),
            api_format: Some("openai".into()),
            max_retries: 3,
            retry_interval: Duration::from_millis(1),
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("stream-permanent").unwrap(),
            "retry-model",
            vec![Message::text(MessageRole::User, "hi")],
        )
        .unwrap()
        .with_stream(true);
        let mut callback: crate::ModelEventCallback<'_> = Box::new(|_| {});
        let result = provider
            .stream_message_async_with_callback(request, Some(&mut callback))
            .await;
        drop(callback);
        assert!(result.is_err());
        // `expect(1)` on the mock fails the test on drop if the 400 was retried.
    }

    #[tokio::test]
    async fn streaming_callback_request_does_not_retry_insufficient_balance() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        // HTTP 402 insufficient_balance never recovers by waiting: exactly one attempt.
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ResponseTemplate::new(402).set_body_string(
                r#"{"error":{"message":"本分组为余额计费，请充值或者切换分组。","type":"insufficient_balance"}}"#,
            ))
            .expect(1)
            .mount(&server)
            .await;
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".into(),
            base_url: format!("{}/v1/chat/completions", server.uri()),
            api_key: "fixture-only".into(),
            model: "retry-model".into(),
            api_format: Some("openai".into()),
            max_retries: 5,
            retry_interval: Duration::from_millis(1),
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("stream-billing").unwrap(),
            "retry-model",
            vec![Message::text(MessageRole::User, "hi")],
        )
        .unwrap()
        .with_stream(true);
        let mut callback: crate::ModelEventCallback<'_> = Box::new(|_| {});
        let result = provider
            .stream_message_async_with_callback(request, Some(&mut callback))
            .await;
        drop(callback);
        let error = result.expect_err("402 must fail");
        assert!(crate::errors::is_billing_error(&error), "{error}");
        // `expect(1)` fails the test on drop if the 402 was retried.
    }

    #[tokio::test]
    async fn anthropic_callback_stream_retries_transient_failure_before_output() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        // First attempt: transient 503 before any model event. Second: success.
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(503).set_body_string("busy"))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(concat!(
                        "event: message_start\n",
                        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_retry\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[],\"model\":\"retry-model\",\"stop_reason\":null,\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
                        "event: content_block_start\n",
                        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                        "event: content_block_delta\n",
                        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
                        "event: content_block_stop\n",
                        "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                        "event: message_delta\n",
                        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
                        "event: message_stop\n",
                        "data: {\"type\":\"message_stop\"}\n\n"
                    )),
            )
            .expect(1)
            .mount(&server)
            .await;
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "anthropic".into(),
            base_url: server.uri(),
            api_key: "fixture-only".into(),
            model: "retry-model".into(),
            api_format: Some("anthropic".into()),
            max_retries: 2,
            retry_interval: Duration::from_millis(1),
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("anthropic-stream-retry").unwrap(),
            "retry-model",
            vec![Message::text(MessageRole::User, "hi")],
        )
        .unwrap()
        .with_stream(true);
        let mut callback: crate::ModelEventCallback<'_> = Box::new(|_| {});
        let response = provider
            .stream_message_async_with_callback(request, Some(&mut callback))
            .await
            .expect("second attempt should succeed");
        drop(callback);
        assert!(
            response
                .events
                .iter()
                .any(|e| matches!(e, QueryEvent::Transition { reason, .. } if reason.starts_with("api_retry:"))),
            "retry must be surfaced as a transition event"
        );
    }

    #[tokio::test]
    async fn anthropic_callback_stream_does_not_retry_permanent_errors() {
        use wiremock::{
            Mock, MockServer, ResponseTemplate,
            matchers::{method, path},
        };
        let server = MockServer::start().await;
        // HTTP 400 is permanent: exactly one attempt must be made.
        Mock::given(method("POST"))
            .and(path("/v1/messages"))
            .respond_with(ResponseTemplate::new(400).set_body_string("bad request"))
            .expect(1)
            .mount(&server)
            .await;
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "anthropic".into(),
            base_url: server.uri(),
            api_key: "fixture-only".into(),
            model: "retry-model".into(),
            api_format: Some("anthropic".into()),
            max_retries: 3,
            retry_interval: Duration::from_millis(1),
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("anthropic-stream-permanent").unwrap(),
            "retry-model",
            vec![Message::text(MessageRole::User, "hi")],
        )
        .unwrap()
        .with_stream(true);
        let mut callback: crate::ModelEventCallback<'_> = Box::new(|_| {});
        let result = provider
            .stream_message_async_with_callback(request, Some(&mut callback))
            .await;
        drop(callback);
        assert!(result.is_err());
        // `expect(1)` on the mock fails the test on drop if the 400 was retried.
    }

    #[tokio::test]
    async fn timeout_reason_is_not_double_prefixed_by_classifier() {
        // A real reqwest timeout: a listener that accepts but never answers.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let _hold = std::thread::spawn(move || {
            let _conn = listener.accept();
            std::thread::sleep(Duration::from_secs(5));
        });
        let client = reqwest::Client::builder()
            .timeout(Duration::from_millis(200))
            .build()
            .unwrap();
        let error = client
            .get(format!("http://{addr}/v1/chat/completions"))
            .send()
            .await
            .unwrap_err();
        assert!(error.is_timeout());
        let classified = classify_reqwest_error(error);
        let ApiError::TimedOut { reason } = &classified else {
            panic!("expected TimedOut, got {classified:?}");
        };
        // The GUI wraps this once via core.timeout; the final text must carry
        // the prefix exactly once. Compare against the template so the check is
        // locale-independent.
        let prefix = poem_i18n::t_with_params("core.timeout", &[("reason", "")]);
        let rendered = poem_i18n::t_with_params("core.timeout", &[("reason", reason)]);
        let prefix = prefix.trim_end();
        assert!(rendered.starts_with(prefix), "{rendered}");
        assert_eq!(
            rendered.matches(prefix).count(),
            1,
            "prefix must appear once: {rendered}"
        );
    }

    #[test]
    fn test_is_retryable() {
        assert!(
            ApiError::ProviderUnavailable {
                reason: "test".to_string()
            }
            .is_retryable()
        );
        assert!(
            ApiError::TimedOut {
                reason: "test".to_string()
            }
            .is_retryable()
        );
        assert!(
            !ApiError::InvalidRequest {
                reason: "test".to_string()
            }
            .is_retryable()
        );
    }

    #[test]
    fn test_find_sse_event_boundary() {
        // \n\n 分隔符
        assert_eq!(find_sse_event_boundary("data: hello\n\n"), Some(13));
        // \r\n\r\n 分隔符
        assert_eq!(find_sse_event_boundary("data: hello\r\n\r\n"), Some(15));
        // \r\r 分隔符
        assert_eq!(find_sse_event_boundary("data: hello\r\r"), Some(13));
        // 无边界
        assert_eq!(find_sse_event_boundary("data: hello"), None);
        // 空缓冲区
        assert_eq!(find_sse_event_boundary(""), None);
        // 优先匹配 \r\n\r\n（最长匹配）
        assert_eq!(
            find_sse_event_boundary("data: a\r\n\r\ndata: b\n\n"),
            Some(11)
        );
    }

    #[tokio::test]
    async fn test_stream_message_routes_responses_base_url() {
        // A `/v1/responses` base_url must hit the Responses endpoint and parse
        // the Responses wire shape (not Chat Completions / Anthropic), which is
        // what caused the garbled-text regression when switching providers.
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/responses"))
            .and(wiremock::matchers::header("authorization", "Bearer test-key"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"id":"resp_1","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"responses ok"}],"status":"completed"}],"usage":{"input_tokens":3,"output_tokens":2,"total_tokens":5}}"#,
            ))
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".to_string(),
            base_url: format!("{}/v1/responses", mock_server.uri()),
            api_key: "test-key".to_string(),
            model: "gpt-4".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("responses-route").unwrap(),
            "gpt-4",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_stream(false);

        let response = provider.stream_message_async(request).await.unwrap();

        assert_eq!(response.stop_reason.as_deref(), Some("end_turn"));
        assert_eq!(response.usage.input_tokens, 3);
        assert_eq!(response.usage.output_tokens, 2);
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.role == MessageRole::Assistant
                    && message.text_content() == "responses ok"
        )));
    }

    #[tokio::test]
    async fn test_stream_message_routes_responses_via_explicit_api_format() {
        // cc-switch semantics: an explicitly configured `api.format = responses`
        // is authoritative over both the base_url path and the model name. Here
        // the URL has no Responses suffix and the model is a plain chat model,
        // but the config explicit value must still force `/v1/responses`.
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/responses"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"id":"resp_explicit","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"explicit responses"}],"status":"completed"}],"usage":{"input_tokens":1,"output_tokens":1}}"#,
            ))
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".to_string(),
            base_url: mock_server.uri(), // no /v1/responses suffix
            api_key: "test-key".to_string(),
            api_format: Some("responses".to_string()), // cc-switch explicit value
            model: "gpt-4".to_string(),                // not a Responses-native model
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("responses-explicit-format").unwrap(),
            "gpt-4",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_stream(false);

        let response = provider.stream_message_async(request).await.unwrap();
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message } if message.text_content() == "explicit responses"
        )));
    }

    #[tokio::test]
    async fn test_responses_profile_with_custom_model_never_dispatches_messages() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
                .and(wiremock::matchers::path("/v1/messages"))
                .respond_with(wiremock::ResponseTemplate::new(403).set_body_json(serde_json::json!({
                    "error":{"type":"permission_error", "message":"This group does not allow /v1/messages dispatch"}
                })))
                .expect(0)
                .mount(&server).await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
                .and(wiremock::matchers::path("/v1/responses"))
                .and(wiremock::matchers::header("authorization", "Bearer fixture-key"))
                .and(wiremock::matchers::body_partial_json(serde_json::json!({
                    "model":"custom-model", "input":[{"role":"user", "content":[{"type":"input_text", "text":"hello"}]}]
                })))
                .respond_with(|request: &wiremock::Request| {
                    let body: serde_json::Value = request.body_json().unwrap();
                    if body["stream"] == true {
                        wiremock::ResponseTemplate::new(200)
                            .insert_header("content-type", "text/event-stream")
                            .set_body_string(concat!(
                                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"correct protocol\",\"output_index\":0}\n\n",
                                "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
                            ))
                    } else {
                        wiremock::ResponseTemplate::new(200).set_body_string(
                            r#"{"id":"resp_profile","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"correct protocol"}],"status":"completed"}],"usage":{"input_tokens":1,"output_tokens":1}}"#,
                        )
                    }
                })
                .expect(9)
                .mount(&server).await;
        for api_format in [None, Some("auto".to_string()), Some(String::new())] {
            let provider = RealModelProvider::new(RealProviderConfig {
                provider_name: "responses".into(),
                api_format,
                base_url: format!("{}/v1", server.uri()),
                api_key: "fixture-key".into(),
                model: "custom-model".into(),
                max_retries: 0,
                ..Default::default()
            })
            .unwrap();
            // Exercise connection testing, buffered streaming, and the live
            // callback path used by GUI/CLI queries against the same gateway.
            for (stream, with_callback) in [(false, false), (true, false), (true, true)] {
                let request = ModelRequest::new(
                    SessionId::new("responses-profile").unwrap(),
                    "custom-model",
                    vec![Message::text(MessageRole::User, "hello")],
                )
                .unwrap()
                .with_stream(stream);
                let mut observed = 0;
                let mut callback: crate::ModelEventCallback<'_> = Box::new(|_| observed += 1);
                let response = provider
                    .stream_message_async_with_callback(
                        request,
                        with_callback.then_some(&mut callback),
                    )
                    .await
                    .unwrap();
                drop(callback);
                assert!(response.events.iter().any(|event| matches!(
                        event, QueryEvent::Message { message } if message.text_content() == "correct protocol"
                    )));
                if with_callback {
                    assert!(observed > 0);
                }
            }
        }
    }

    #[tokio::test]
    async fn test_stream_message_routes_responses_for_gpt5_model() {
        // A bare OpenAI base_url (no path) with a Responses-native model must
        // also route to /v1/responses.
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/responses"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(
                r#"{"id":"resp_2","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"gpt5 via responses"}],"status":"completed"}],"usage":{"input_tokens":1,"output_tokens":1}}"#,
            ))
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".to_string(),
            base_url: mock_server.uri(),
            api_key: "test-key".to_string(),
            model: "gpt-5".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("responses-model-route").unwrap(),
            "gpt-5",
            vec![Message::text(MessageRole::User, "ping")],
        )
        .unwrap()
        .with_stream(false);

        let response = provider.stream_message_async(request).await.unwrap();
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.text_content() == "gpt5 via responses"
        )));
    }

    #[tokio::test]
    async fn test_responses_streaming_routes_and_parses_text_delta() {
        // Streaming Responses SSE: text deltas + completed with usage.
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/responses"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(concat!(
                        "event: response.output_text.delta\n",
                        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"stream \",\"output_index\":0}\n\n",
                        "event: response.output_text.delta\n",
                        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"ok\",\"output_index\":0}\n\n",
                        "event: response.completed\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":4,\"output_tokens\":2}}}\n\n",
                    )),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".to_string(),
            base_url: format!("{}/v1/responses", mock_server.uri()),
            api_key: "test-key".to_string(),
            model: "gpt-4".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("responses-stream").unwrap(),
            "gpt-4",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
        .with_stream(true);

        let response = provider.stream_message_async(request).await.unwrap();

        assert_eq!(response.stop_reason.as_deref(), Some("end_turn"));
        assert_eq!(response.usage.input_tokens, 4);
        assert_eq!(response.usage.output_tokens, 2);
        // Final assembled message must contain the concatenated streamed text.
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.text_content() == "stream ok"
        )));
    }

    #[tokio::test]
    async fn test_responses_streaming_emits_tool_call() {
        // Streaming Responses SSE with a function_call: the canonical result
        // must carry a ToolUse block and tool_use stop reason.
        let mock_server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/responses"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(concat!(
                        "event: response.output_item.added\n",
                        "data: {\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{\"type\":\"function_call\",\"id\":\"fc_1\",\"name\":\"Read\",\"call_id\":\"call_abc\"}}\n\n",
                        "event: response.function_call_arguments.delta\n",
                        "data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"call_id\":\"call_abc\",\"delta\":\"{\\\"path\\\":\\\"/x\\\"}\"}\n\n",
                        "event: response.completed\n",
                        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}}\n\n",
                    )),
            )
            .expect(1)
            .mount(&mock_server)
            .await;

        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".to_string(),
            base_url: format!("{}/v1/responses", mock_server.uri()),
            api_key: "test-key".to_string(),
            model: "gpt-4".to_string(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("responses-tool").unwrap(),
            "gpt-4",
            vec![Message::text(MessageRole::User, "read")],
        )
        .unwrap()
        .with_stream(true);

        let response = provider.stream_message_async(request).await.unwrap();
        assert_eq!(response.stop_reason.as_deref(), Some("tool_use"));
        assert!(response.events.iter().any(|event| matches!(
            event,
            QueryEvent::Message { message }
                if message.content.iter().any(|b| matches!(
                    b,
                    ContentBlock::ToolUse { name, input_json, .. }
                        if name == "Read" && input_json.contains("/x")
                ))
        )));
    }

    #[tokio::test]
    async fn test_protocol_switch_reuses_canonical_tool_pair() {
        // Same canonical history (assistant tool_use + user tool_result) must
        // build valid requests for both Chat Completions and Responses without
        // mutation, proving mid-session switching is safe.
        let tool_use = ContentBlock::ToolUse {
            id: ToolUseId::new("call_pair").unwrap(),
            name: "Bash".to_string(),
            input_json: r#"{"command":"ls"}"#.to_string(),
        };
        let tool_result = ContentBlock::ToolResult {
            tool_use_id: ToolUseId::new("call_pair").unwrap(),
            content: "file1 file2".to_string(),
            is_error: false,
        };
        let messages = vec![
            Message::text(MessageRole::User, "list files"),
            Message::new(MessageRole::Assistant, vec![tool_use.clone()]),
            Message::new(MessageRole::User, vec![tool_result.clone()]),
            Message::text(MessageRole::User, "thanks"),
        ];

        // Chat Completions path.
        let chat_cfg = RealProviderConfig {
            provider_name: "openai".to_string(),
            model: "gpt-4".to_string(),
            ..Default::default()
        };
        let chat_body = build_openai_chat_request(
            &ModelRequest::new(SessionId::new("sw").unwrap(), "gpt-4", messages.clone()).unwrap(),
            &chat_cfg,
        )
        .unwrap();
        let chat_msgs = chat_body["messages"].as_array().unwrap();
        let has_tool_role = chat_msgs
            .iter()
            .any(|m| m["role"] == "tool" && m["tool_call_id"] == "call_pair");
        let has_assistant_tool_calls = chat_msgs.iter().any(|m| {
            m["role"] == "assistant"
                && m["tool_calls"]
                    .as_array()
                    .map(|t| t.iter().any(|tc| tc["id"] == "call_pair"))
                    .unwrap_or(false)
        });
        assert!(has_tool_role && has_assistant_tool_calls);

        // Responses path.
        let resp_cfg = RealProviderConfig {
            provider_name: "openai".to_string(),
            model: "gpt-5".to_string(),
            ..Default::default()
        };
        let resp_body = build_responses_request(
            &ModelRequest::new(SessionId::new("sw").unwrap(), "gpt-5", messages.clone()).unwrap(),
            &resp_cfg,
        )
        .unwrap();
        let resp_input = resp_body["input"].as_array().unwrap();
        let has_fc = resp_input
            .iter()
            .any(|i| i["type"] == "function_call" && i["call_id"] == "call_pair");
        let has_fco = resp_input
            .iter()
            .any(|i| i["type"] == "function_call_output" && i["call_id"] == "call_pair");
        assert!(has_fc && has_fco);

        // The canonical history was not mutated by either builder.
        assert_eq!(
            messages,
            vec![
                Message::text(MessageRole::User, "list files"),
                Message::new(MessageRole::Assistant, vec![tool_use]),
                Message::new(MessageRole::User, vec![tool_result]),
                Message::text(MessageRole::User, "thanks"),
            ]
        );
    }
}

#[cfg(test)]
mod custom_reasoning_tests {
    use super::*;
    fn request(model: &str) -> ModelRequest {
        ModelRequest::new(
            SessionId::new("reasoning-wire-test").unwrap(),
            model,
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap()
    }
    #[test]
    fn custom_reasoning_wire_formats_and_default_omission() {
        let request = request("gpt-6.1-sol");
        let mut config = RealProviderConfig::default();
        config.temperature = Some(0.5);
        let default_chat = build_openai_chat_request(&request, &config).unwrap();
        let default_responses =
            crate::formats::responses::build_responses_request(&request, &config).unwrap();
        assert!(default_chat.get("reasoning_effort").is_none());
        assert!(default_responses.get("reasoning").is_none());
        for level in crate::custom_reasoning::LEVELS {
            config.custom_reasoning_effort = Some((*level).into());
            let chat = build_openai_chat_request(&request, &config).unwrap();
            let responses =
                crate::formats::responses::build_responses_request(&request, &config).unwrap();
            assert_eq!(chat["reasoning_effort"], *level);
            assert_eq!(responses["reasoning"]["effort"], *level);
            assert!(chat.get("temperature").is_none());
            assert!(responses.get("temperature").is_none());
        }
        config.custom_reasoning_effort = None;
        assert_eq!(
            build_openai_chat_request(&request, &config).unwrap(),
            default_chat
        );
        assert_eq!(
            crate::formats::responses::build_responses_request(&request, &config).unwrap(),
            default_responses
        );
    }
    #[test]
    fn anthropic_custom_effort_is_structured_and_cache_isolated() {
        let request = request("claude-opus-4-6");
        let mut config = RealProviderConfig::default();
        let default_provider = RealModelProvider::new(config.clone()).unwrap();
        let original = serde_json::to_value(default_provider.build_request(&request)).unwrap();
        config.custom_reasoning_effort = Some("max".into());
        let custom = RealModelProvider::new(config).unwrap();
        let body = serde_json::to_value(custom.build_request(&request)).unwrap();
        assert_eq!(body["output_config"]["effort"], "max");
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert!(body.get("effort").is_none());
        assert!(original.get("output_config").is_none());
        assert!(original.get("thinking").is_none());
        assert_ne!(
            default_provider.response_cache_namespace(),
            custom.response_cache_namespace()
        );
    }
    #[test]
    fn unsupported_custom_level_is_rejected_without_downgrade() {
        let mut config = RealProviderConfig::default();
        config.custom_reasoning_effort = Some("max".into());
        assert!(build_openai_chat_request(&request("gpt-5.2"), &config).is_err());
        assert!(build_openai_chat_request(&request("gpt-4.1"), &config).is_err());
        config.custom_reasoning_effort = Some("bogus".into());
        assert!(build_openai_chat_request(&request("gpt-6.1-sol"), &config).is_err());
    }
}

#[cfg(test)]
mod mixed_protocol_history_tests {
    use super::*;
    #[test]
    fn same_history_encodes_tool_ids_and_attachments_without_unsigned_reasoning() {
        let history = vec![
            Message::new(
                MessageRole::User,
                vec![ContentBlock::Image {
                    media_type: "image/png".into(),
                    data: "aGVsbG8=".into(),
                    detail: Some(poem_protocol::ImageDetail::High),
                }],
            ),
            Message::new(
                MessageRole::Assistant,
                vec![
                    ContentBlock::Thinking {
                        thinking: "private history thought".into(),
                        state: None,
                    },
                    ContentBlock::ToolUse {
                        id: ToolUseId::new("call_switch").unwrap(),
                        name: "Read".into(),
                        input_json: "{}".into(),
                    },
                ],
            ),
            Message::new(
                MessageRole::User,
                vec![ContentBlock::ToolResultBlocks {
                    tool_use_id: ToolUseId::new("call_switch").unwrap(),
                    content: vec![
                        poem_protocol::ToolResultContentBlock::Text {
                            text: "tool output".into(),
                        },
                        poem_protocol::ToolResultContentBlock::Image {
                            media_type: "image/png".into(),
                            data: "dG9vbC1pbWFnZQ==".into(),
                        },
                    ],
                    is_error: false,
                }],
            ),
            Message::text(MessageRole::Assistant, "finished"),
            Message::text(MessageRole::User, "continue"),
        ];
        let request = ModelRequest::new(
            SessionId::new("switch-test").unwrap(),
            "claude-sonnet-4-6",
            history.clone(),
        )
        .unwrap();
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let anthropic = serde_json::to_value(provider.build_request(&request)).unwrap();
        let chat = build_openai_chat_request(&request, &RealProviderConfig::default()).unwrap();
        let responses = crate::formats::responses::build_responses_request(
            &request,
            &RealProviderConfig::default(),
        )
        .unwrap();
        for body in [&anthropic, &chat, &responses] {
            let serialized = body.to_string();
            assert!(serialized.contains("call_switch"));
            assert!(serialized.contains("aGVsbG8="));
            assert!(serialized.contains("dG9vbC1pbWFnZQ=="));
            assert!(!serialized.contains("private history thought"));
        }
        assert!(
            anthropic["messages"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["content"].to_string().contains("tool_result"))
        );
        assert_eq!(chat["messages"][2]["tool_call_id"], "call_switch");
        assert!(
            responses["input"]
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["type"] != "reasoning")
        );
        // Conversion must not change persisted/display history.
        assert_eq!(
            chat["messages"][0]["content"][0]["image_url"]["detail"],
            "high"
        );
        assert_eq!(responses["input"][0]["content"][0]["detail"], "high");
        assert_eq!(request.messages, history);
    }
    #[test]
    fn chat_tool_errors_keep_failure_status() {
        let block = ContentBlock::ToolResult {
            tool_use_id: ToolUseId::new("error-call").unwrap(),
            content: "permission denied".into(),
            is_error: true,
        };
        let wire = openai_tool_result_message_from_content_block(&block).unwrap();
        assert_eq!(wire["content"], "[error] permission denied");
    }

    #[test]
    fn anthropic_thinking_is_structured_json() {
        let mut request = ModelRequest::new(
            SessionId::new("thinking-json").unwrap(),
            "claude-sonnet-4-6",
            vec![Message::text(MessageRole::User, "hello")],
        )
        .unwrap();
        request.thinking_config = crate::thinking::ThinkingConfig::on();
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let body = serde_json::to_value(provider.build_request(&request)).unwrap();
        assert_eq!(body["thinking"]["type"], "enabled");
        assert_eq!(
            body["thinking"]["budget_tokens"],
            u64::from(provider.config.max_tokens - 1).min(10000)
        );
    }
}

#[cfg(test)]
mod reported_responses_wire_regression {
    use super::*;
    #[tokio::test]
    async fn fresh_agent_request_posts_input_to_responses_endpoint() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("POST"))
            .and(wiremock::matchers::path("/v1/responses"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id":"fixture-response","status":"completed","output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"ok"}]}],"usage":{"input_tokens":1,"output_tokens":1}
            }))).expect(1).mount(&server).await;
        let provider = RealModelProvider::new(RealProviderConfig {
            provider_name: "openai".into(),
            base_url: server.uri(),
            api_key: "fixture".into(),
            api_format: Some("responses".into()),
            model: "gpt-4".into(),
            max_retries: 0,
            ..Default::default()
        })
        .unwrap();
        let request = ModelRequest::new(
            SessionId::new("fresh-agent-wire").unwrap(),
            "gpt-4",
            vec![
                Message::text(MessageRole::System, "agent instructions"),
                Message::text(MessageRole::User, "inspect the workspace"),
            ],
        )
        .unwrap()
        .with_stream(false);
        provider.stream_message_async(request).await.unwrap();
        let received = server.received_requests().await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&received[0].body).unwrap();
        assert_eq!(
            body["input"][0]["content"][0]["text"],
            "inspect the workspace"
        );
    }

    fn empty_tool_name_start(name: &str) -> AnthropicStreamEvent {
        AnthropicStreamEvent::ContentBlockStart {
            index: 0,
            content_block: AnthropicContentBlock::ToolUse {
                id: "toolu_1".to_string(),
                name: name.to_string(),
                input: serde_json::json!({}),
            },
        }
    }

    #[test]
    fn empty_tool_name_stream_start_creates_no_block() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("empty-tool-name").unwrap();
        let mut events = Vec::new();
        let mut blocks = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason = None;

        let stream_events = provider.process_stream_event(
            empty_tool_name_start(""),
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );

        assert!(blocks[0].is_none());
        assert!(
            !stream_events
                .iter()
                .any(|e| matches!(e, crate::ModelStreamEvent::ToolCallStarted { .. }))
        );
    }

    #[test]
    fn empty_tool_name_whitespace_only_is_ignored() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("empty-tool-name-ws").unwrap();
        let mut events = Vec::new();
        let mut blocks = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason = None;

        let stream_events = provider.process_stream_event(
            empty_tool_name_start("   "),
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );

        assert!(blocks[0].is_none());
        assert!(
            !stream_events
                .iter()
                .any(|e| matches!(e, crate::ModelStreamEvent::ToolCallStarted { .. }))
        );
    }

    #[test]
    fn empty_tool_name_non_streaming_returns_none() {
        let blank = super::anthropic_content_block_to_protocol(AnthropicContentBlock::ToolUse {
            id: "toolu_1".to_string(),
            name: "  ".to_string(),
            input: serde_json::json!({}),
        });
        assert!(blank.is_none());

        let normal = super::anthropic_content_block_to_protocol(AnthropicContentBlock::ToolUse {
            id: "toolu_1".to_string(),
            name: "Read".to_string(),
            input: serde_json::json!({}),
        });
        assert!(matches!(
            normal,
            Some(ContentBlock::ToolUse { ref name, .. }) if name == "Read"
        ));
    }

    #[test]
    fn empty_tool_name_late_deltas_are_ignored() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("empty-tool-name-late").unwrap();
        let mut events = Vec::new();
        let mut blocks = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason = None;

        provider.process_stream_event(
            empty_tool_name_start(""),
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        let delta = provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockDelta {
                index: 0,
                delta: AnthropicDelta::InputJsonDelta {
                    partial_json: r#"{"path":"README.md"}"#.to_string(),
                },
            },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );
        let stop = provider.process_stream_event(
            AnthropicStreamEvent::ContentBlockStop { index: 0 },
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );

        assert!(blocks[0].is_none());
        assert!(delta.is_empty());
        assert!(stop.is_empty());
    }

    #[test]
    fn empty_tool_name_normal_tool_still_streams() {
        let provider = RealModelProvider::new(RealProviderConfig::default()).unwrap();
        let session_id = SessionId::new("empty-tool-name-normal").unwrap();
        let mut events = Vec::new();
        let mut blocks = Vec::new();
        let mut usage = Usage::default();
        let mut stop_reason = None;

        let stream_events = provider.process_stream_event(
            empty_tool_name_start("Read"),
            &mut events,
            &mut blocks,
            &mut usage,
            &mut stop_reason,
            &session_id,
        );

        assert!(matches!(
            blocks[0],
            Some(StreamContentBlock::ToolUse { ref name, .. }) if name == "Read"
        ));
        assert!(stream_events.iter().any(|e| matches!(
            e,
            crate::ModelStreamEvent::ToolCallStarted { index: 0, name, .. } if name == "Read"
        )));
    }
}
