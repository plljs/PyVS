//! 带唯一错误码的限流错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-rate-limit 错误码范围：0xP000S001 - 0xP000SFFF

use thiserror::Error;

/// 带唯一错误码的限流错误。
///
/// 错误码：
/// - 0xP000S001: Exceeded
/// - 0xP000S002: Internal
/// - 0xP000S003: InvalidConfig
#[derive(Debug, Error)]
pub enum RateLimitError {
    /// [0xP000S001] 速率限制已超出。
    #[error("[0xP000S001] Rate limit exceeded")]
    Exceeded,

    /// [0xP000S002] 限流器内部错误。
    #[error("[0xP000S002] Rate limiter error: {0}")]
    Internal(String),

    /// [0xP000S003] 无效的限流配置。
    #[error("[0xP000S003] Invalid rate limit configuration: {0}")]
    InvalidConfig(String),
}

pub type RateLimitResult<T> = std::result::Result<T, RateLimitError>;

impl RateLimitError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            RateLimitError::Exceeded => "0xP000S001",
            RateLimitError::Internal(_) => "0xP000S002",
            RateLimitError::InvalidConfig(_) => "0xP000S003",
        }
    }
}
