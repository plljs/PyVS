//! API 错误分类与可重试判断模块。
//!
//! 本模块对齐 TS `services/api/errors.ts`，将底层 `ApiError` 映射为上层可消费的类别，
//! 并提供 prompt 过长检测、token 差距解析和综合重试判断。

use crate::ApiError;

/// Prompt 过长错误标识常量。
///
/// 对齐旧实现 `services/api/errors.ts` 中的 PROMPT_TOO_LONG_ERROR_MESSAGE。
pub const PROMPT_TOO_LONG_ERROR_MESSAGE: &str = "prompt is too long";

/// API 错误类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiErrorCategory {
    /// 可重试的临时错误。
    Retryable,
    /// 请求不合法，不应重试。
    InvalidRequest,
    /// 认证错误。
    Authentication,
    /// 账户余额不足、额度用尽或需要充值。重试没有意义，必须由用户处理。
    Billing,
    /// 速率限制。
    RateLimit,
    /// 请求被取消。
    Cancelled,
    /// Prompt 过长。
    PromptTooLong,
    /// 工具使用不匹配。
    ToolUseMismatch,
    /// 服务过载。
    Overloaded,
    /// 未知错误。
    Unknown,
}

/// 对 API 错误进行分类。
///
/// `error` 是 API 错误；返回值是错误类别。
pub fn categorize_error(error: &ApiError) -> ApiErrorCategory {
    match error {
        ApiError::Http { reason } => classify_http_error(reason),
        ApiError::ProviderUnavailable { .. } => ApiErrorCategory::Retryable,
        ApiError::TimedOut { .. } => ApiErrorCategory::Retryable,
        ApiError::RateLimit { .. } => ApiErrorCategory::RateLimit,
        ApiError::InvalidRequest { reason } => classify_invalid_request(reason),
        ApiError::PromptTooLong { .. } => ApiErrorCategory::PromptTooLong,
        ApiError::MaxOutputTokens { .. } => ApiErrorCategory::InvalidRequest,
        ApiError::FallbackTriggered { .. } => ApiErrorCategory::Retryable,
        ApiError::Parse { .. } => ApiErrorCategory::Unknown,
        ApiError::Cancelled => ApiErrorCategory::Cancelled,
    }
}

/// 对 HTTP 错误进行分类。
///
/// `reason` 是 HTTP 错误原因；返回值是错误类别。
fn classify_http_error(reason: &str) -> ApiErrorCategory {
    if is_billing_error_message(reason) {
        ApiErrorCategory::Billing
    } else if reason.contains("429") {
        ApiErrorCategory::RateLimit
    } else if reason.contains("401") || reason.contains("403") {
        ApiErrorCategory::Authentication
    } else if reason.contains("500")
        || reason.contains("502")
        || reason.contains("503")
        || reason.contains("504")
    {
        ApiErrorCategory::Retryable
    } else if reason.contains("529") {
        ApiErrorCategory::Overloaded
    } else {
        ApiErrorCategory::Unknown
    }
}

/// 对 InvalidRequest 错误进行细分分类。
///
/// `reason` 是错误原因；返回值是更精确的错误类别。
fn classify_invalid_request(reason: &str) -> ApiErrorCategory {
    let lower = reason.to_lowercase();
    if is_prompt_too_long_message(reason) {
        ApiErrorCategory::PromptTooLong
    } else if lower.contains("tool_use") && lower.contains("mismatch") {
        ApiErrorCategory::ToolUseMismatch
    } else if lower.contains("overloaded") {
        ApiErrorCategory::Overloaded
    } else {
        ApiErrorCategory::InvalidRequest
    }
}

/// 判断错误文本是否表示账户余额不足、额度用尽或需要充值（计费/配额类错误）。
///
/// 这类错误重试不会成功，必须由用户充值或切换分组/密钥。识别依据：
/// HTTP 402，或服务端返回的常见计费错误标识（`insufficient_balance`、
/// `insufficient_quota`、`billing_hard_limit_reached`、`payment_required` 等），
/// 以及中文网关常见的「余额不足」「请充值」「额度已用尽」。
/// 429 + 配额耗尽（`insufficient_quota`）同样属于这一类：OpenAI 用 429 返回它，
/// 但它不会因为等待而恢复。
pub fn is_billing_error_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("http 402")
        || lower.contains("insufficient_balance")
        || lower.contains("insufficient_quota")
        || lower.contains("insufficient balance")
        || lower.contains("insufficient credit")
        || lower.contains("billing_hard_limit")
        || lower.contains("payment_required")
        || lower.contains("payment required")
        || lower.contains("exceeded your current quota")
        || lower.contains("credit balance is too low")
        || message.contains("余额不足")
        || message.contains("请充值")
        || message.contains("额度已用尽")
        || message.contains("额度不足")
}

/// 判断 API 错误是否为计费/配额类错误。
pub fn is_billing_error(error: &ApiError) -> bool {
    match error {
        ApiError::Http { reason } | ApiError::RateLimit { reason, .. } => {
            is_billing_error_message(reason)
        }
        _ => false,
    }
}

/// 判断错误消息是否为 prompt 过长错误。
///
/// `message` 是 API 返回的错误消息；返回值为 true 表示该错误可以通过 compact 恢复。
/// 对齐旧实现 `services/api/errors.ts` 中的 isPromptTooLongMessage。
pub fn is_prompt_too_long_message(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains(PROMPT_TOO_LONG_ERROR_MESSAGE)
        || lower.contains("context_length_exceeded")
        || lower.contains("request too large")
}

/// 从 prompt 过长错误消息中解析 token 数量信息。
///
/// `message` 是 API 返回的错误消息；返回值是 `(used_tokens, max_tokens)` 元组。
/// 对齐旧实现 `services/api/errors.ts` 中的 parsePromptTooLongTokenCounts。
///
/// 支持的格式：
/// - "prompt is too long: 100000 tokens > 90000 maximum"
/// - SDK/JSON 包装后的同等文本。
pub fn parse_prompt_too_long_token_counts(message: &str) -> Option<(usize, usize)> {
    extract_prompt_too_long_actual_and_limit(message)
}

/// 获取 prompt 过长时的 token 差距。
///
/// `message` 是 API 返回的错误消息；返回值是需要释放的 token 数。
/// 对齐旧实现 `services/api/errors.ts` 中的 getPromptTooLongTokenGap。
pub fn get_prompt_too_long_token_gap(message: &str) -> Option<usize> {
    if let Some((used, max)) = parse_prompt_too_long_token_counts(message)
        && max > 0
        && used > max
    {
        return Some(used - max);
    }
    None
}

fn extract_prompt_too_long_actual_and_limit(message: &str) -> Option<(usize, usize)> {
    let lower = message.to_lowercase();
    let prompt_index = lower.find(PROMPT_TOO_LONG_ERROR_MESSAGE)?;
    let after_prompt = &message[prompt_index + PROMPT_TOO_LONG_ERROR_MESSAGE.len()..];
    let tokens_index = after_prompt.to_lowercase().find("token")?;
    let before_tokens = &after_prompt[..tokens_index];
    let actual = last_number(before_tokens)?;
    let after_tokens = &after_prompt[tokens_index..];
    let greater_than_index = after_tokens.find('>')?;
    let after_greater_than = &after_tokens[greater_than_index + 1..];
    let limit = first_number(after_greater_than)?;
    Some((actual, limit))
}

fn first_number(text: &str) -> Option<usize> {
    text.split(|c: char| !c.is_ascii_digit())
        .find(|part| !part.is_empty())
        .and_then(|part| part.parse().ok())
}

fn last_number(text: &str) -> Option<usize> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .filter_map(|part| part.parse().ok())
        .last()
}

/// 判断错误是否可重试。
///
/// `error` 是 API 错误；返回值表示是否应重试该请求。
pub fn is_retryable_error(error: &ApiError) -> bool {
    matches!(
        categorize_error(error),
        ApiErrorCategory::Retryable | ApiErrorCategory::RateLimit
    )
}

/// 从 HTTP 状态码判断是否可重试。
pub fn is_retryable_status(status: u16) -> bool {
    matches!(status, 429 | 500 | 502 | 503 | 504)
}

/// 判断是否为认证错误。
pub fn is_authentication_error(error: &ApiError) -> bool {
    matches!(categorize_error(error), ApiErrorCategory::Authentication)
}

/// 判断是否为速率限制错误。
pub fn is_rate_limit_error(error: &ApiError) -> bool {
    matches!(categorize_error(error), ApiErrorCategory::RateLimit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categorizes_retryable_errors() {
        assert_eq!(
            categorize_error(&ApiError::ProviderUnavailable {
                reason: "down".to_string()
            }),
            ApiErrorCategory::Retryable
        );
        assert_eq!(
            categorize_error(&ApiError::TimedOut {
                reason: "slow".to_string()
            }),
            ApiErrorCategory::Retryable
        );
    }

    #[test]
    fn billing_errors_are_detected_and_never_retryable() {
        let balance = ApiError::Http {
            reason: "API HTTP request failed: HTTP 402: {\"error\":{\"message\":\"本分组为余额计费，请充值或者切换分组。\",\"type\":\"insufficient_balance\"}}".to_string(),
        };
        assert!(is_billing_error(&balance));
        assert_eq!(categorize_error(&balance), ApiErrorCategory::Billing);
        assert!(!is_retryable_error(&balance));

        let quota = ApiError::RateLimit {
            reason: "HTTP 429: You exceeded your current quota (insufficient_quota)".to_string(),
            retry_after_seconds: None,
        };
        assert!(is_billing_error(&quota));
        assert!(!balance.is_retryable());
        assert!(!quota.is_retryable());

        let plain_rate_limit = ApiError::RateLimit {
            reason: "HTTP 429".to_string(),
            retry_after_seconds: Some(3),
        };
        assert!(!is_billing_error(&plain_rate_limit));
        assert!(plain_rate_limit.is_retryable());
        assert!(!is_billing_error(&ApiError::Http {
            reason: "HTTP 503: busy".to_string()
        }));
    }

    #[test]
    fn categorizes_invalid_request() {
        assert_eq!(
            categorize_error(&ApiError::InvalidRequest {
                reason: "bad".to_string()
            }),
            ApiErrorCategory::InvalidRequest
        );
    }

    #[test]
    fn categorizes_cancelled() {
        assert_eq!(
            categorize_error(&ApiError::Cancelled),
            ApiErrorCategory::Cancelled
        );
    }

    #[test]
    fn categorizes_rate_limit_from_http() {
        assert_eq!(
            categorize_error(&ApiError::Http {
                reason: "HTTP 429 Too Many Requests".to_string()
            }),
            ApiErrorCategory::RateLimit
        );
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
    fn retryable_error_detection() {
        assert!(is_retryable_error(&ApiError::ProviderUnavailable {
            reason: "test".to_string()
        }));
        assert!(!is_retryable_error(&ApiError::Cancelled));
        assert!(!is_retryable_error(&ApiError::InvalidRequest {
            reason: "test".to_string()
        }));
    }

    #[test]
    fn prompt_too_long_message_detection() {
        assert!(is_prompt_too_long_message("prompt is too long"));
        assert!(is_prompt_too_long_message("Prompt is too long for model"));
        assert!(is_prompt_too_long_message("context_length_exceeded"));
        assert!(is_prompt_too_long_message("Request too large"));
        assert!(!is_prompt_too_long_message("rate limit exceeded"));
        assert!(!is_prompt_too_long_message("internal server error"));
    }

    #[test]
    fn parse_token_counts_two_numbers() {
        let result =
            parse_prompt_too_long_token_counts("prompt is too long: 100000 tokens > 90000 maximum");
        assert_eq!(result, Some((100000, 90000)));
    }

    #[test]
    fn parse_token_counts_requires_legacy_prompt_too_long_prefix_and_limit() {
        let result = parse_prompt_too_long_token_counts("prompt is too long: 100000 tokens");
        assert_eq!(result, None);
    }

    #[test]
    fn get_token_gap() {
        let gap = get_prompt_too_long_token_gap(
            "APIError: prompt is too long: 137500 tokens > 135000 maximum",
        );
        assert_eq!(gap, Some(2500));
    }

    #[test]
    fn get_token_gap_no_max() {
        let gap = get_prompt_too_long_token_gap("prompt is too long: 100000 tokens");
        assert_eq!(gap, None);
    }

    #[test]
    fn parse_token_counts_does_not_treat_unrelated_numbers_as_gap() {
        assert_eq!(
            parse_prompt_too_long_token_counts(
                "HTTP 400 model poem-sonnet-4-20250514 returned context_length_exceeded: 100000 > 90000"
            ),
            None
        );
    }

    #[test]
    fn categorizes_prompt_too_long() {
        assert_eq!(
            categorize_error(&ApiError::PromptTooLong {
                reason: "prompt is too long".to_string()
            }),
            ApiErrorCategory::PromptTooLong
        );
    }

    #[test]
    fn categorizes_prompt_too_long_in_invalid_request() {
        assert_eq!(
            categorize_error(&ApiError::InvalidRequest {
                reason: "prompt is too long: 100000 tokens".to_string()
            }),
            ApiErrorCategory::PromptTooLong
        );
    }

    #[test]
    fn categorizes_overloaded() {
        assert_eq!(
            categorize_error(&ApiError::Http {
                reason: "HTTP 529 Overloaded".to_string()
            }),
            ApiErrorCategory::Overloaded
        );
    }

    #[test]
    fn categorizes_authentication() {
        assert_eq!(
            categorize_error(&ApiError::Http {
                reason: "HTTP 401 Unauthorized".to_string()
            }),
            ApiErrorCategory::Authentication
        );
    }
}
