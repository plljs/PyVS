//! 通用重试与退避策略。
//!
//! 本模块提供基于 `ApiError` 的指数退避重试，并兼容服务端 `retry-after` 建议。
//! 重试只处理临时故障；取消、参数错误、解析错误和 prompt 过长不会被重复发送。
use crate::ApiError;
use poem_i18n::t_with_params;
use std::thread;
use std::time::Duration;

/// Render the stable retry transition as a user-facing diagnostic for GUI and CLI.
/// Keep error text intact: provider bodies may themselves contain spaces or `=`.
pub fn format_retry_notice(reason: &str) -> Option<String> {
    let detail = reason.strip_prefix("api_retry:")?.trim();
    let parse = || {
        let (provider, rest) = detail.strip_prefix("provider=")?.split_once(" retry=")?;
        let (attempts, rest) = rest.split_once(" wait_ms=")?;
        let (wait_ms, error) = rest.split_once(" error=")?;
        let (attempt, max_retries) = attempts.split_once('/')?;
        let attempt = attempt.parse::<u32>().ok()?;
        let max_retries = max_retries.parse::<u32>().ok()?;
        let seconds = wait_ms.parse::<u64>().ok()?.div_ceil(1000);
        Some(t_with_params(
            "api.retryNotice",
            &[
                ("provider", provider),
                ("attempt", &attempt.to_string()),
                ("max_retries", &max_retries.to_string()),
                ("seconds", &seconds.to_string()),
                ("error", error),
            ],
        ))
    };
    Some(parse().unwrap_or_else(|| detail.to_string()))
}

/// 重试配置。
#[derive(Debug, Clone)]
pub struct RetryConfig {
    /// 最大重试次数。
    pub max_retries: u32,
    /// 初始退避时间。
    pub initial_backoff: Duration,
    /// 最大退避时间。
    pub max_backoff: Duration,
    /// 退避倍数。
    pub backoff_multiplier: f64,
}

impl RetryConfig {
    /// 创建重试配置。
    pub fn new(max_retries: u32, initial_backoff: Duration) -> Self {
        Self {
            max_retries,
            initial_backoff,
            max_backoff: Duration::from_secs(60),
            backoff_multiplier: 2.0,
        }
    }

    /// 创建默认配置（3 次重试，1 秒初始退避）。
    pub fn default_config() -> Self {
        Self::new(3, Duration::from_secs(1))
    }

    /// 设置最大退避时间。
    pub fn with_max_backoff(mut self, max_backoff: Duration) -> Self {
        self.max_backoff = max_backoff;
        self
    }

    /// 设置退避倍数。
    pub fn with_multiplier(mut self, multiplier: f64) -> Self {
        self.backoff_multiplier = multiplier;
        self
    }
}

impl Default for RetryConfig {
    fn default() -> Self {
        Self::default_config()
    }
}

/// 判断错误是否可重试。
pub fn is_retryable(error: &ApiError) -> bool {
    if crate::errors::is_billing_error(error) {
        return false;
    }
    match error {
        ApiError::Http { reason } => ![
            "HTTP 400", "HTTP 401", "HTTP 403", "HTTP 404", "HTTP 405", "HTTP 406", "HTTP 409",
            "HTTP 415", "HTTP 422",
        ]
        .iter()
        .any(|status| reason.contains(status)),
        ApiError::ProviderUnavailable { .. } => true,
        ApiError::TimedOut { .. } => true,
        ApiError::RateLimit { .. } => true,
        ApiError::InvalidRequest { .. } => false,
        ApiError::PromptTooLong { .. } => false,
        ApiError::MaxOutputTokens { .. } => false,
        ApiError::FallbackTriggered { .. } => false,
        ApiError::Parse { .. } => false,
        ApiError::Cancelled => false,
    }
}

/// 带重试的操作执行。
///
/// 对齐 TS `withRetry.ts` 的指数退避重试逻辑：
/// - 指数退避：每次失败后等待时间翻倍
/// - Jitter：添加随机抖动避免惊群效应（对齐 TS `retryAfterWithJitter`）
/// - Rate limit 优先：429 响应中的 `retry-after` 优先于退避计算
pub fn with_retry<T, F>(config: &RetryConfig, mut operation: F) -> Result<T, ApiError>
where
    F: FnMut() -> Result<T, ApiError>,
{
    let mut last_error = None;
    let mut backoff = config.initial_backoff;

    for attempt in 0..=config.max_retries {
        match operation() {
            Ok(result) => return Ok(result),
            Err(error) => {
                if !is_retryable(&error) || attempt == config.max_retries {
                    return Err(error);
                }

                // 429 特殊处理：服务端明确给出 retry-after 时，优先遵循该等待时间。
                let sleep_duration = if let ApiError::RateLimit {
                    retry_after_seconds: Some(secs),
                    ..
                } = &error
                {
                    Duration::from_secs(*secs)
                } else {
                    // 添加 jitter（0% ~ 25% 随机抖动，避免惊群效应）
                    // 对齐 TS `retryAfterWithJitter` 逻辑
                    let jitter_fraction = 0.25;
                    let jitter = backoff.as_secs_f64() * jitter_fraction * simple_jitter(attempt);
                    Duration::from_secs_f64(backoff.as_secs_f64() + jitter)
                };

                last_error = Some(error);
                thread::sleep(sleep_duration);
                backoff = Duration::from_secs_f64(
                    (backoff.as_secs_f64() * config.backoff_multiplier)
                        .min(config.max_backoff.as_secs_f64()),
                );
            }
        }
    }

    Err(last_error.unwrap_or_else(|| ApiError::ProviderUnavailable {
        reason: t_with_params("api.retriesExhaustedNoError", &[]),
    }))
}

/// 简单 jitter 函数。
///
/// 基于尝试次数生成 0.0 ~ 1.0 之间的确定性抖动值。
/// 使用 attempt 作为伪随机种子，避免引入真正的随机数生成器。
/// 对齐 TS 中使用 `Math.random()` 的 jitter 行为。
fn simple_jitter(attempt: u32) -> f64 {
    // 使用简单的哈希替代 Math.random()
    // 结果范围 [0.0, 1.0)
    let hash = ((attempt as u64).wrapping_mul(2654435761)) % 1000;
    hash as f64 / 1000.0
}

/// 从 HTTP 状态码判断是否可重试。
pub fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 409 | 429 | 500 | 502 | 503 | 504 | 529)
}

/// 解析 Retry-After 头。
pub fn parse_retry_after(header: &str) -> Option<Duration> {
    if let Ok(seconds) = header.trim().parse::<u64>() {
        Some(Duration::from_secs(seconds))
    } else {
        None
    }
}

// =============================================================================
// 持久重试模式
// =============================================================================

/// Persistent retry 常量（对齐 TS）。
pub const PERSISTENT_MAX_BACKOFF_MS: u64 = 300_000; // 5 min
pub const PERSISTENT_RESET_CAP_MS: u64 = 6 * 60 * 60 * 1000; // 6 hr
pub const HEARTBEAT_INTERVAL_MS: u64 = 60_000; // 1 min

/// Persistent retry 配置。
///
/// 对齐 TS `withRetry.ts`，当启用 persistent retry 时，
/// 遇到 429/529 等瞬时容量错误不放弃，而是持续等待并重试。
#[derive(Debug, Clone, Copy)]
pub struct PersistentRetryConfig {
    /// 是否启用 persistent retry。
    pub enabled: bool,
    /// 最大退避时间（默认 5 分钟）。
    pub max_backoff_ms: u64,
    /// 重置上限（默认 6 小时）。
    pub reset_cap_ms: u64,
    /// 心跳间隔（默认 1 分钟）。
    pub heartbeat_interval_ms: u64,
}

impl Default for PersistentRetryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_backoff_ms: PERSISTENT_MAX_BACKOFF_MS,
            reset_cap_ms: PERSISTENT_RESET_CAP_MS,
            heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS,
        }
    }
}

impl PersistentRetryConfig {
    /// 创建默认配置。
    pub fn new() -> Self {
        Self::default()
    }

    /// 从环境变量读取配置。
    ///
    /// 对齐 TS `POEM_PERSISTENT_RETRY_ENABLED`。
    pub fn from_env() -> Self {
        let enabled = std::env::var("POEM_PERSISTENT_RETRY_ENABLED")
            .ok()
            .and_then(|v| v.parse::<bool>().ok())
            .unwrap_or(false);
        Self {
            enabled,
            max_backoff_ms: PERSISTENT_MAX_BACKOFF_MS,
            reset_cap_ms: PERSISTENT_RESET_CAP_MS,
            heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS,
        }
    }

    /// 设置是否启用。
    pub fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// 设置最大退避时间。
    pub fn with_max_backoff_ms(mut self, max_backoff_ms: u64) -> Self {
        self.max_backoff_ms = max_backoff_ms;
        self
    }
}

/// 计算 persistent retry 的退避时间。
///
/// 对齐 TS `getRetryDelay(persistentAttempt, retryAfter, PERSISTENT_MAX_BACKOFF_MS)`。
pub fn get_persistent_retry_delay(
    persistent_attempt: u32,
    retry_after: Option<Duration>,
    max_backoff_ms: u64,
) -> Duration {
    // Retry-After 优先
    if let Some(retry_after) = retry_after {
        return retry_after;
    }

    // 指数退避：base_delay * 2^(attempt-1)，上限 max_backoff
    let base_delay_ms = 1000; // 1 second
    let delay_ms =
        (base_delay_ms * 2u64.pow(persistent_attempt.saturating_sub(1))).min(max_backoff_ms);
    Duration::from_millis(delay_ms)
}

/// 判断是否为瞬时容量错误（支持 persistent retry）。
///
/// 对齐 TS `isTransientCapacityError`，检测 429、529 等可恢复的容量错误。
pub fn is_transient_capacity_error(error: &ApiError) -> bool {
    matches!(error, ApiError::RateLimit { .. }) || is_529_error(error)
}

/// 判断是否为 529 错误（模型过载）。
///
/// 对齐 TS `is529Error`。
pub fn is_529_error(error: &ApiError) -> bool {
    if let ApiError::Http { reason } = error {
        reason.contains("529")
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_notice_preserves_provider_error_and_formats_backoff() {
        let error = "[api.provider_unavailable] HTTP 503: {\"error\":\"busy retry=now\"}";
        let notice = format_retry_notice(&format!(
            "api_retry: provider=Local Provider retry=2/10 wait_ms=10001 error={error}"
        ))
        .unwrap();
        assert!(notice.contains("2/10"));
        assert!(notice.contains("11"));
        assert!(notice.contains("Local Provider"));
        assert!(notice.contains(error));
        assert!(!notice.contains("wait_ms="));
        assert_eq!(
            format_retry_notice("api_retry: legacy notice"),
            Some("legacy notice".into())
        );
        assert!(format_retry_notice("tool_timeout").is_none());
    }

    #[test]
    fn retryable_errors() {
        assert!(is_retryable(&ApiError::Http {
            reason: "test".to_string()
        }));
        assert!(is_retryable(&ApiError::TimedOut {
            reason: "test".to_string()
        }));
        assert!(!is_retryable(&ApiError::Cancelled));
        assert!(!is_retryable(&ApiError::InvalidRequest {
            reason: "test".to_string()
        }));
    }

    #[test]
    fn retry_succeeds_on_third_attempt() {
        let config = RetryConfig::new(3, Duration::from_millis(1));
        let mut attempts = 0;
        let result = with_retry(&config, || {
            attempts += 1;
            if attempts < 3 {
                Err(ApiError::Http {
                    reason: "transient".to_string(),
                })
            } else {
                Ok("success")
            }
        });
        assert_eq!(result.unwrap(), "success");
        assert_eq!(attempts, 3);
    }

    #[test]
    fn retry_fails_on_non_retryable() {
        let config = RetryConfig::new(3, Duration::from_millis(1));
        let mut attempts = 0;
        let result: Result<(), _> = with_retry(&config, || {
            attempts += 1;
            Err(ApiError::Cancelled)
        });
        assert!(result.is_err());
        assert_eq!(attempts, 1);
    }

    #[test]
    fn model_not_found_http_error_is_not_retried() {
        let config = RetryConfig::new(5, Duration::from_millis(1));
        let mut attempts = 0;
        let result: Result<(), _> = with_retry(&config, || {
            attempts += 1;
            Err(ApiError::Http {
                reason: "HTTP 404: model_not_found".to_string(),
            })
        });
        assert!(result.is_err());
        assert_eq!(attempts, 1);
    }

    #[test]
    fn retryable_status_codes() {
        assert!(is_retryable_status(429));
        assert!(is_retryable_status(500));
        assert!(is_retryable_status(503));
        assert!(!is_retryable_status(200));
        assert!(!is_retryable_status(400));
    }

    #[test]
    fn parse_retry_after_header() {
        assert_eq!(parse_retry_after("30"), Some(Duration::from_secs(30)));
        assert_eq!(parse_retry_after(" 60 "), Some(Duration::from_secs(60)));
        assert_eq!(parse_retry_after("invalid"), None);
    }

    #[test]
    fn structured_output_retry_json_parse_failure() {
        let policy = StructuredOutputRetryPolicy::new(None, 3);
        assert!(policy.should_retry("not valid json"));
        assert!(!policy.should_retry("{\"valid\": true}"));
    }

    #[test]
    fn structured_output_retry_with_schema() {
        let schema = serde_json::json!({
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": {"type": "string"}
            }
        });
        let policy = StructuredOutputRetryPolicy::new(Some(schema), 3);
        // 缺少必需字段 name
        assert!(policy.should_retry("{\"age\": 25}"));
        // 包含必需字段
        assert!(!policy.should_retry("{\"name\": \"test\"}"));
    }

    #[test]
    fn structured_output_retry_max_retries() {
        let policy = StructuredOutputRetryPolicy::new(None, 2);
        assert_eq!(policy.max_retries(), 2);
    }
}

// =============================================================================
// 结构化输出重试
// =============================================================================

/// 结构化输出重试策略。
///
/// 对齐 TS `services/structuredOutputRetry.ts`：当模型返回的 JSON
/// 解析失败或不符合 schema 时，自动重试并注入错误上下文。
/// 用于 Agent Tool 的 structured output 和工具的 JSON schema 验证。
#[derive(Debug, Clone)]
pub struct StructuredOutputRetryPolicy {
    /// JSON schema（可选，用于验证响应结构）。
    schema: Option<serde_json::Value>,
    /// 最大重试次数。
    max_retries: usize,
}

impl StructuredOutputRetryPolicy {
    /// 创建结构化输出重试策略。
    ///
    /// `schema` 是可选的 JSON schema；`max_retries` 是最大重试次数。
    pub fn new(schema: Option<serde_json::Value>, max_retries: usize) -> Self {
        Self {
            schema,
            max_retries,
        }
    }

    /// 创建默认策略（无 schema，最多 3 次重试）。
    pub fn default_policy() -> Self {
        Self::new(None, 3)
    }

    /// 返回最大重试次数。
    pub fn max_retries(&self) -> usize {
        self.max_retries
    }

    /// 判断是否需要重试。
    ///
    /// 当响应不是有效的 JSON，或不符合 schema 时返回 `true`。
    /// 对齐 TS `shouldRetryStructuredOutput`。
    pub fn should_retry(&self, response: &str) -> bool {
        // 尝试解析 JSON
        let parsed: serde_json::Value = match serde_json::from_str(response) {
            Ok(parsed) => parsed,
            Err(_) => return true,
        };

        // 如果有 schema，使用共享递归校验器。
        if let Some(schema) = &self.schema
            && poem_protocol::validate_json_schema(&parsed, schema).is_err()
        {
            return true; // Schema 验证失败，需要重试
        }

        false
    }

    /// 生成重试上下文消息。
    ///
    /// 对齐 TS `getRetryContext`：将解析错误注入到下一轮请求的系统提示中。
    pub fn retry_context_message(&self, response: &str, error_type: &str) -> String {
        format!(
            "Previous structured output attempt failed: {}. The response was: '{}'. Please try again and ensure the output is valid JSON matching the required schema.",
            error_type,
            response.chars().take(200).collect::<String>() // 截断长响应
        )
    }
}

impl Default for StructuredOutputRetryPolicy {
    fn default() -> Self {
        Self::default_policy()
    }
}
