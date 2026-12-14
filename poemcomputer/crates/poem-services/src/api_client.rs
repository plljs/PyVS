//! API 客户端服务。
//!
//! 本模块对齐 TS `services/api/`，提供 API 客户端、错误分类、重试逻辑和日志。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Duration;

// ─── Error Classification ────────────────────────────────────────────────────

/// API 错误分类（对齐 TS classifyAPIError）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApiErrorClass {
    /// 请求中止。
    Aborted,
    /// API 超时。
    ApiTimeout,
    /// 连接错误。
    ConnectionError,
    /// SSL 证书错误。
    SslCertError,
    /// 速率限制 (429)。
    RateLimit,
    /// 服务器过载 (529)。
    ServerOverload,
    /// 重复 529 错误。
    Repeated529,
    /// 紧急容量关闭。
    CapacityOffSwitch,
    /// 提示太长。
    PromptTooLarge,
    /// PDF 太大。
    PdfTooLarge,
    /// PDF 受密码保护。
    PdfPasswordProtected,
    /// 图像太大。
    ImageTooLarge,
    /// 工具使用不匹配。
    ToolUseMismatch,
    /// 意外的 tool_result。
    UnexpectedToolResult,
    /// 重复 tool_use ID。
    DuplicateToolUseId,
    /// 无效模型。
    InvalidModel,
    /// 信用余额不足。
    CreditBalanceLow,
    /// 无效 API 密钥。
    InvalidApiKey,
    /// 令牌已撤销。
    TokenRevoked,
    /// OAuth 组织不允许。
    OauthOrgNotAllowed,
    /// 认证失败。
    AuthError,
    /// Bedrock 模型访问错误。
    BedrockModelAccess,
    /// 服务器错误 (5xx)。
    ServerError,
    /// 客户端错误 (4xx)。
    ClientError,
    /// 未知错误。
    Unknown,
}

impl ApiErrorClass {
    /// 从 HTTP 状态码和错误消息分类。
    pub fn classify(status: Option<u16>, message: &str) -> Self {
        // 超时检查
        if message.to_lowercase().contains("timeout") || message.contains("Request was aborted") {
            return if message.contains("aborted") {
                Self::Aborted
            } else {
                Self::ApiTimeout
            };
        }

        // SSL 错误
        if message.to_lowercase().contains("ssl") || message.to_lowercase().contains("certificate")
        {
            return Self::SslCertError;
        }

        // 连接错误
        if message.to_lowercase().contains("connection")
            || message.to_lowercase().contains("econnreset")
            || message.to_lowercase().contains("epipe")
        {
            return Self::ConnectionError;
        }

        // 提示太长
        if message.to_lowercase().contains("prompt is too long") {
            return Self::PromptTooLarge;
        }

        // PDF 错误
        if message.contains("maximum of") && message.contains("PDF pages") {
            return Self::PdfTooLarge;
        }
        if message.contains("PDF specified is password protected") {
            return Self::PdfPasswordProtected;
        }

        // 图像错误
        if message.contains("image exceeds") && message.contains("maximum") {
            return Self::ImageTooLarge;
        }
        if message.contains("image dimensions exceed") && message.contains("many-image") {
            return Self::ImageTooLarge;
        }

        // 工具使用错误
        if message.contains("tool_use") && message.contains("tool_result") {
            return Self::ToolUseMismatch;
        }
        if message.contains("unexpected `tool_use_id`") {
            return Self::UnexpectedToolResult;
        }
        if message.contains("tool_use` ids must be unique") {
            return Self::DuplicateToolUseId;
        }

        // 模型错误
        if message.to_lowercase().contains("invalid model name") {
            return Self::InvalidModel;
        }

        // 计费错误
        if message.to_lowercase().contains("credit balance") {
            return Self::CreditBalanceLow;
        }

        // 认证错误
        if message.to_lowercase().contains("x-api-key") {
            return Self::InvalidApiKey;
        }
        if message.contains("OAuth token has been revoked") {
            return Self::TokenRevoked;
        }
        if message.contains("OAuth authentication is currently not allowed") {
            return Self::OauthOrgNotAllowed;
        }

        // 容量关闭
        if message.contains("capacity") && message.contains("off") {
            return Self::CapacityOffSwitch;
        }

        // 基于状态码
        match status {
            Some(529) => Self::ServerOverload,
            Some(429) => Self::RateLimit,
            Some(401) | Some(403) => Self::AuthError,
            Some(404) => Self::InvalidModel,
            Some(s) if s >= 500 => Self::ServerError,
            Some(s) if s >= 400 => Self::ClientError,
            _ => Self::Unknown,
        }
    }

    /// 是否可重试。
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::ApiTimeout
                | Self::ConnectionError
                | Self::SslCertError
                | Self::RateLimit
                | Self::ServerOverload
                | Self::ServerError
                | Self::AuthError
                | Self::TokenRevoked
        )
    }

    /// 是否是认证错误。
    pub fn is_auth_error(&self) -> bool {
        matches!(
            self,
            Self::InvalidApiKey | Self::TokenRevoked | Self::OauthOrgNotAllowed | Self::AuthError
        )
    }

    /// 是否是容量错误。
    pub fn is_capacity_error(&self) -> bool {
        matches!(
            self,
            Self::RateLimit | Self::ServerOverload | Self::Repeated529 | Self::CapacityOffSwitch
        )
    }
}

// ─── API Error ───────────────────────────────────────────────────────────────

/// API 错误。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    /// HTTP 状态码。
    pub status: Option<u16>,
    /// 错误消息。
    pub message: String,
    /// 错误分类。
    pub error_class: ApiErrorClass,
    /// 响应头。
    pub headers: HashMap<String, String>,
    /// 请求 ID。
    pub request_id: Option<String>,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self.status {
            Some(s) => write!(f, "[{code}] {} {}", s, self.message),
            None => write!(f, "[{code}] {}", self.message),
        }
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    ///
    /// 错误码占用 poem-services api_client 子范围 0xP0014031。
    pub fn error_code(&self) -> &'static str {
        "0xP0014031"
    }

    /// 从状态码和消息创建。
    pub fn new(status: Option<u16>, message: impl Into<String>) -> Self {
        let msg = message.into();
        let error_class = ApiErrorClass::classify(status, &msg);
        Self {
            status,
            message: msg,
            error_class,
            headers: HashMap::new(),
            request_id: None,
        }
    }

    /// 获取 Retry-After 头。
    pub fn retry_after_ms(&self) -> Option<u64> {
        self.headers
            .get("retry-after")
            .and_then(|v| v.parse::<u64>().ok())
            .map(|s| s * 1000)
    }

    /// 获取速率限制重置时间。
    pub fn rate_limit_reset_ms(&self) -> Option<u64> {
        self.headers
            .get("poemai-ratelimit-unified-reset")
            .and_then(|v| v.parse::<u64>().ok())
            .map(|s| s * 1000)
    }

    /// 是否应该重试。
    pub fn should_retry(&self) -> bool {
        // 529 过载
        if self.status == Some(529) {
            return true;
        }
        // 429 速率限制
        if self.status == Some(429) {
            return true;
        }
        // 408 超时
        if self.status == Some(408) {
            return true;
        }
        // 409 锁超时
        if self.status == Some(409) {
            return true;
        }
        // 401 认证失败（可刷新）
        if self.status == Some(401) {
            return true;
        }
        // 403 token revoked
        if self.status == Some(403) && self.message.contains("revoked") {
            return true;
        }
        // 5xx 服务器错误
        if let Some(s) = self.status
            && s >= 500
        {
            return true;
        }
        // 连接/超时错误
        self.error_class.is_retryable()
    }
}

// ─── Retry Logic ─────────────────────────────────────────────────────────────

const DEFAULT_MAX_RETRIES: u32 = 10;
const BASE_DELAY_MS: u64 = 500;
const MAX_DELAY_MS: u64 = 32_000;
const MAX_529_RETRIES: u32 = 3;

/// 重试配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryConfig {
    /// 最大重试次数。
    pub max_retries: u32,
    /// 基础延迟（毫秒）。
    pub base_delay_ms: u64,
    /// 最大延迟（毫秒）。
    pub max_delay_ms: u64,
    /// 最大 529 重试次数。
    pub max_529_retries: u32,
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self {
            max_retries: DEFAULT_MAX_RETRIES,
            base_delay_ms: BASE_DELAY_MS,
            max_delay_ms: MAX_DELAY_MS,
            max_529_retries: MAX_529_RETRIES,
        }
    }
}

/// 计算重试延迟（指数退避 + 抖动）。
pub fn get_retry_delay(attempt: u32, retry_after_ms: Option<u64>, config: &RetryConfig) -> u64 {
    if let Some(after) = retry_after_ms {
        return after;
    }
    let base = config
        .base_delay_ms
        .saturating_mul(1u64 << (attempt.saturating_sub(1)));
    let capped = base.min(config.max_delay_ms);
    // 简单抖动：±25%
    let jitter = capped / 4;
    capped + jitter
}

/// 重试结果。
#[derive(Debug)]
pub enum RetryResult<T> {
    /// 成功。
    Success(T),
    /// 不可重试的错误。
    FatalError(ApiError),
    /// 重试耗尽。
    Exhausted { attempts: u32, last_error: ApiError },
}

// ─── Request/Response Logging ────────────────────────────────────────────────

/// 日志级别。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// API 日志条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiLogEntry {
    /// 日志级别。
    pub level: LogLevel,
    /// 消息。
    pub message: String,
    /// 请求 ID。
    pub request_id: Option<String>,
    /// 方法。
    pub method: Option<String>,
    /// 路径。
    pub path: Option<String>,
    /// 状态码。
    pub status: Option<u16>,
    /// 延迟（毫秒）。
    pub latency_ms: Option<u64>,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

/// API 日志服务。
#[derive(Debug, Default)]
pub struct ApiLogger {
    entries: Vec<ApiLogEntry>,
    debug_enabled: bool,
}

impl ApiLogger {
    /// 创建日志服务。
    pub fn new(debug_enabled: bool) -> Self {
        Self {
            entries: Vec::new(),
            debug_enabled,
        }
    }

    /// 记录请求。
    pub fn log_request(&mut self, method: &str, path: &str, request_id: Option<&str>) {
        if !self.debug_enabled {
            return;
        }
        self.entries.push(ApiLogEntry {
            level: LogLevel::Debug,
            message: format!("[API REQUEST] {} {}", method, path),
            request_id: request_id.map(String::from),
            method: Some(method.to_string()),
            path: Some(path.to_string()),
            status: None,
            latency_ms: None,
            timestamp: chrono::Utc::now(),
        });
    }

    /// 记录响应。
    pub fn log_response(
        &mut self,
        method: &str,
        path: &str,
        status: u16,
        latency: Duration,
        request_id: Option<&str>,
    ) {
        let level = if status >= 500 {
            LogLevel::Error
        } else if status >= 400 {
            LogLevel::Warn
        } else {
            LogLevel::Info
        };
        self.entries.push(ApiLogEntry {
            level,
            message: format!(
                "[API RESPONSE] {} {} -> {} ({}ms)",
                method,
                path,
                status,
                latency.as_millis()
            ),
            request_id: request_id.map(String::from),
            method: Some(method.to_string()),
            path: Some(path.to_string()),
            status: Some(status),
            latency_ms: Some(latency.as_millis() as u64),
            timestamp: chrono::Utc::now(),
        });
    }

    /// 记录错误。
    pub fn log_error(&mut self, error: &ApiError, attempt: u32) {
        self.entries.push(ApiLogEntry {
            level: LogLevel::Error,
            message: format!(
                "[API ERROR] attempt={} status={:?} class={:?} msg={}",
                attempt, error.status, error.error_class, error.message
            ),
            request_id: error.request_id.clone(),
            method: None,
            path: None,
            status: error.status,
            latency_ms: None,
            timestamp: chrono::Utc::now(),
        });
    }

    /// 记录重试。
    pub fn log_retry(&mut self, attempt: u32, delay_ms: u64, error: &ApiError) {
        self.entries.push(ApiLogEntry {
            level: LogLevel::Warn,
            message: format!(
                "[API RETRY] attempt={} delay={}ms error={}",
                attempt, delay_ms, error.message
            ),
            request_id: error.request_id.clone(),
            method: None,
            path: None,
            status: error.status,
            latency_ms: None,
            timestamp: chrono::Utc::now(),
        });
    }

    /// 获取所有日志。
    pub fn entries(&self) -> &[ApiLogEntry] {
        &self.entries
    }

    /// 清空日志。
    pub fn flush(&mut self) -> Vec<ApiLogEntry> {
        std::mem::take(&mut self.entries)
    }
}

// ─── Gateway Detection ───────────────────────────────────────────────────────

/// 已知网关类型。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum KnownGateway {
    LiteLLM,
    Helicone,
    Portkey,
    CloudflareAIGateway,
    Kong,
    Braintrust,
    Databricks,
    Unknown(String),
}

impl KnownGateway {
    /// 从响应头检测网关。
    pub fn from_headers(headers: &HashMap<String, String>) -> Option<Self> {
        for key in headers.keys() {
            let k = key.to_lowercase();
            if k.starts_with("x-litellm-") {
                return Some(Self::LiteLLM);
            }
            if k.starts_with("helicone-") {
                return Some(Self::Helicone);
            }
            if k.starts_with("x-portkey-") {
                return Some(Self::Portkey);
            }
            if k.starts_with("cf-aig-") {
                return Some(Self::CloudflareAIGateway);
            }
            if k.starts_with("x-kong-") {
                return Some(Self::Kong);
            }
            if k.starts_with("x-bt-") {
                return Some(Self::Braintrust);
            }
        }
        None
    }

    /// 从基础 URL 检测网关。
    pub fn from_base_url(base_url: &str) -> Option<Self> {
        if let Ok(url) = url::Url::parse(base_url) {
            let host = url.host_str().unwrap_or("").to_lowercase();
            if host.ends_with(".cloud.databricks.com")
                || host.ends_with(".azuredatabricks.net")
                || host.ends_with(".gcp.databricks.com")
            {
                return Some(Self::Databricks);
            }
        }
        None
    }
}

// ─── Usage Tracking ──────────────────────────────────────────────────────────

/// API 使用量统计。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiUsage {
    /// 输入 token 数。
    pub input_tokens: u64,
    /// 输出 token 数。
    pub output_tokens: u64,
    /// 缓存创建 token 数。
    pub cache_creation_tokens: u64,
    /// 缓存读取 token 数。
    pub cache_read_tokens: u64,
    /// 总请求数。
    pub total_requests: u64,
    /// 总错误数。
    pub total_errors: u64,
    /// 总延迟（毫秒）。
    pub total_latency_ms: u64,
}

impl ApiUsage {
    /// 合并使用量。
    pub fn merge(&mut self, other: &ApiUsage) {
        self.input_tokens += other.input_tokens;
        self.output_tokens += other.output_tokens;
        self.cache_creation_tokens += other.cache_creation_tokens;
        self.cache_read_tokens += other.cache_read_tokens;
        self.total_requests += other.total_requests;
        self.total_errors += other.total_errors;
        self.total_latency_ms += other.total_latency_ms;
    }

    /// 总 token 数。
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }

    /// 平均延迟。
    pub fn avg_latency_ms(&self) -> u64 {
        if self.total_requests == 0 {
            0
        } else {
            self.total_latency_ms / self.total_requests
        }
    }
}

// ─── Bootstrap ───────────────────────────────────────────────────────────────

/// API 引导信息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiBootstrap {
    /// 是否已认证。
    pub authenticated: bool,
    /// 用户 ID。
    pub user_id: Option<String>,
    /// 组织 ID。
    pub org_id: Option<String>,
    /// 可用模型列表。
    pub available_models: Vec<String>,
    /// 客户端数据。
    pub client_data: Option<serde_json::Value>,
    /// 额外模型选项。
    pub additional_model_options: Vec<ModelOption>,
}

/// 模型选项。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelOption {
    /// 模型 ID。
    pub value: String,
    /// 显示名称。
    pub label: String,
    /// 描述。
    pub description: String,
}

// ─── Client Config ───────────────────────────────────────────────────────────

/// API 客户端配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiClientConfig {
    /// API 密钥。
    pub api_key: Option<String>,
    /// API 基础 URL。
    pub base_url: String,
    /// 最大重试次数。
    pub max_retries: u32,
    /// 请求超时时间（秒）。
    pub timeout_secs: u64,
    /// 是否启用调试日志。
    pub debug_logging: bool,
    /// 自定义请求头。
    pub custom_headers: HashMap<String, String>,
    /// 会话 ID。
    pub session_id: Option<String>,
    /// 容器 ID。
    pub container_id: Option<String>,
}

impl Default for ApiClientConfig {
    fn default() -> Self {
        Self {
            api_key: None,
            base_url: "https://api.anthropic.com".to_string(),
            max_retries: 3,
            timeout_secs: 120,
            debug_logging: false,
            custom_headers: HashMap::new(),
            session_id: None,
            container_id: None,
        }
    }
}

// ─── API Client ──────────────────────────────────────────────────────────────

/// API 客户端。
#[derive(Debug)]
pub struct ApiClient {
    /// 配置。
    config: ApiClientConfig,
    /// 累计使用量。
    total_usage: ApiUsage,
    /// 日志服务。
    logger: ApiLogger,
    /// 引导数据。
    bootstrap: Option<ApiBootstrap>,
    /// 检测到的网关。
    detected_gateway: Option<KnownGateway>,
}

impl ApiClient {
    /// 创建 API 客户端。
    pub fn new(config: ApiClientConfig) -> Self {
        let logger = ApiLogger::new(config.debug_logging);
        let detected_gateway = KnownGateway::from_base_url(&config.base_url);
        Self {
            config,
            total_usage: ApiUsage::default(),
            logger,
            bootstrap: None,
            detected_gateway,
        }
    }

    /// 获取配置。
    pub fn config(&self) -> &ApiClientConfig {
        &self.config
    }

    /// 获取累计使用量。
    pub fn total_usage(&self) -> &ApiUsage {
        &self.total_usage
    }

    /// 累加使用量。
    pub fn accumulate_usage(&mut self, usage: &ApiUsage) {
        self.total_usage.merge(usage);
    }

    /// 重置使用量。
    pub fn reset_usage(&mut self) {
        self.total_usage = ApiUsage::default();
    }

    /// 获取日志。
    pub fn logger(&self) -> &ApiLogger {
        &self.logger
    }

    /// 获取可变日志。
    pub fn logger_mut(&mut self) -> &mut ApiLogger {
        &mut self.logger
    }

    /// 获取引导数据。
    pub fn bootstrap(&self) -> Option<&ApiBootstrap> {
        self.bootstrap.as_ref()
    }

    /// 设置引导数据。
    pub fn set_bootstrap(&mut self, bootstrap: ApiBootstrap) {
        self.bootstrap = Some(bootstrap);
    }

    /// 获取检测到的网关。
    pub fn detected_gateway(&self) -> Option<&KnownGateway> {
        self.detected_gateway.as_ref()
    }

    /// 构建默认请求头。
    pub fn build_headers(&self) -> HashMap<String, String> {
        let mut headers = HashMap::new();
        headers.insert("x-app".to_string(), "cli".to_string());
        headers.insert("Content-Type".to_string(), "application/json".to_string());

        if let Some(ref session_id) = self.config.session_id {
            headers.insert("X-Poem-Code-Session-Id".to_string(), session_id.clone());
        }
        if let Some(ref container_id) = self.config.container_id {
            headers.insert(
                "x-poem-remote-container-id".to_string(),
                container_id.clone(),
            );
        }

        // 自定义头
        for (k, v) in &self.config.custom_headers {
            headers.insert(k.clone(), v.clone());
        }

        headers
    }

    /// 处理 API 错误并记录。
    pub fn handle_error(&mut self, error: &ApiError, attempt: u32) {
        self.total_usage.total_errors += 1;
        self.logger.log_error(error, attempt);
    }

    /// 处理成功响应并记录。
    pub fn handle_success(&mut self, usage: &ApiUsage, latency: Duration) {
        self.total_usage.merge(usage);
        self.total_usage.total_requests += 1;
        self.total_usage.total_latency_ms += latency.as_millis() as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_error_classify_rate_limit() {
        let class = ApiErrorClass::classify(Some(429), "rate limit exceeded");
        assert_eq!(class, ApiErrorClass::RateLimit);
    }

    #[test]
    fn api_error_classify_server_overload() {
        let class = ApiErrorClass::classify(Some(529), "overloaded");
        assert_eq!(class, ApiErrorClass::ServerOverload);
    }

    #[test]
    fn api_error_classify_prompt_too_long() {
        let class = ApiErrorClass::classify(Some(400), "prompt is too long: 137500 tokens");
        assert_eq!(class, ApiErrorClass::PromptTooLarge);
    }

    #[test]
    fn api_error_classify_auth() {
        let class = ApiErrorClass::classify(Some(401), "unauthorized");
        assert_eq!(class, ApiErrorClass::AuthError);
    }

    #[test]
    fn api_error_classify_image_too_large() {
        let class = ApiErrorClass::classify(Some(400), "image exceeds 5 MB maximum");
        assert_eq!(class, ApiErrorClass::ImageTooLarge);
    }

    #[test]
    fn api_error_should_retry() {
        let err = ApiError::new(Some(429), "rate limited");
        assert!(err.should_retry());

        let err = ApiError::new(Some(529), "overloaded");
        assert!(err.should_retry());

        let err = ApiError::new(Some(400), "bad request");
        assert!(!err.should_retry());
    }

    #[test]
    fn api_error_retry_after() {
        let mut err = ApiError::new(Some(429), "rate limited");
        err.headers
            .insert("retry-after".to_string(), "5".to_string());
        assert_eq!(err.retry_after_ms(), Some(5000));
    }

    #[test]
    fn retry_delay_exponential_backoff() {
        let config = RetryConfig::default();
        let d1 = get_retry_delay(1, None, &config);
        let d2 = get_retry_delay(2, None, &config);
        let d3 = get_retry_delay(3, None, &config);
        assert!(d2 > d1);
        assert!(d3 > d2);
    }

    #[test]
    fn retry_delay_respects_retry_after() {
        let config = RetryConfig::default();
        let d = get_retry_delay(1, Some(10_000), &config);
        assert_eq!(d, 10_000);
    }

    #[test]
    fn api_usage_merge() {
        let mut usage1 = ApiUsage {
            input_tokens: 100,
            output_tokens: 50,
            total_requests: 5,
            ..Default::default()
        };
        let usage2 = ApiUsage {
            input_tokens: 200,
            output_tokens: 100,
            total_requests: 3,
            ..Default::default()
        };
        usage1.merge(&usage2);
        assert_eq!(usage1.input_tokens, 300);
        assert_eq!(usage1.output_tokens, 150);
        assert_eq!(usage1.total_tokens(), 450);
        assert_eq!(usage1.total_requests, 8);
    }

    #[test]
    fn api_usage_avg_latency() {
        let usage = ApiUsage {
            total_requests: 10,
            total_latency_ms: 5000,
            ..Default::default()
        };
        assert_eq!(usage.avg_latency_ms(), 500);
    }

    #[test]
    fn api_client_build_headers() {
        let config = ApiClientConfig {
            session_id: Some("sess-123".to_string()),
            ..Default::default()
        };
        let client = ApiClient::new(config);
        let headers = client.build_headers();
        assert_eq!(headers.get("X-Poem-Code-Session-Id").unwrap(), "sess-123");
        assert_eq!(headers.get("x-app").unwrap(), "cli");
    }

    #[test]
    fn api_logger_records_entries() {
        let mut logger = ApiLogger::new(true);
        logger.log_request("POST", "/v1/messages", Some("req-1"));
        logger.log_response(
            "POST",
            "/v1/messages",
            200,
            Duration::from_millis(150),
            Some("req-1"),
        );
        assert_eq!(logger.entries().len(), 2);
    }

    #[test]
    fn api_logger_flush() {
        let mut logger = ApiLogger::new(true);
        logger.log_request("GET", "/health", None);
        let entries = logger.flush();
        assert_eq!(entries.len(), 1);
        assert!(logger.entries().is_empty());
    }

    #[test]
    fn gateway_detection_from_headers() {
        let mut headers = HashMap::new();
        headers.insert("x-litellm-key".to_string(), "val".to_string());
        let gw = KnownGateway::from_headers(&headers);
        assert_eq!(gw, Some(KnownGateway::LiteLLM));
    }

    #[test]
    fn error_class_retryable() {
        assert!(ApiErrorClass::RateLimit.is_retryable());
        assert!(ApiErrorClass::ServerOverload.is_retryable());
        assert!(!ApiErrorClass::PromptTooLarge.is_retryable());
        assert!(!ApiErrorClass::InvalidModel.is_retryable());
    }

    #[test]
    fn error_class_auth() {
        assert!(ApiErrorClass::InvalidApiKey.is_auth_error());
        assert!(ApiErrorClass::TokenRevoked.is_auth_error());
        assert!(!ApiErrorClass::RateLimit.is_auth_error());
    }

    #[test]
    fn error_class_capacity() {
        assert!(ApiErrorClass::RateLimit.is_capacity_error());
        assert!(ApiErrorClass::ServerOverload.is_capacity_error());
        assert!(!ApiErrorClass::AuthError.is_capacity_error());
    }
}
