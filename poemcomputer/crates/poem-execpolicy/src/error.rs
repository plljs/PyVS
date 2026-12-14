//! 带唯一错误码的执行策略错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-execpolicy 错误码范围：0xP000T001 - 0xP000TFFF

use thiserror::Error;

/// 带唯一错误码的执行策略错误。
///
/// 错误码：
/// - 0xP000T001: InvalidDecision
/// - 0xP000T002: InvalidRule
/// - 0xP000T003: InvalidPattern
/// - 0xP000T004: ParseError
/// - 0xP000T005: ValidationError
#[derive(Debug, Error)]
pub enum ExecPolicyError {
    /// [0xP000T001] 无效的决策。
    #[error("[0xP000T001] Invalid decision: {0}")]
    InvalidDecision(String),

    /// [0xP000T002] 无效的规则。
    #[error("[0xP000T002] Invalid rule: {0}")]
    InvalidRule(String),

    /// [0xP000T003] 无效的模式。
    #[error("[0xP000T003] Invalid pattern: {0}")]
    InvalidPattern(String),

    /// [0xP000T004] 策略解析错误。
    #[error("[0xP000T004] Policy parse error: {0}")]
    ParseError(String),

    /// [0xP000T005] 策略校验错误。
    #[error("[0xP000T005] Policy validation error: {0}")]
    ValidationError(String),
}

pub type ExecPolicyResult<T> = std::result::Result<T, ExecPolicyError>;

impl ExecPolicyError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            ExecPolicyError::InvalidDecision(_) => "0xP000T001",
            ExecPolicyError::InvalidRule(_) => "0xP000T002",
            ExecPolicyError::InvalidPattern(_) => "0xP000T003",
            ExecPolicyError::ParseError(_) => "0xP000T004",
            ExecPolicyError::ValidationError(_) => "0xP000T005",
        }
    }
}
