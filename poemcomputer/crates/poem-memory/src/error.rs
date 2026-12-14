//! 带唯一错误码的记忆错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-memory 错误码范围：0xP000B001 - 0xP000B999

use poem_i18n::{t, t_with_params};
use poem_permission::PermissionError;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io;

/// 带唯一错误码的记忆错误。
///
/// 错误码：
/// - 0xP000B001: Permission
/// - 0xP000B002: InvalidInput
/// - 0xP000B003: Io
/// - 0xP000B004: Cancelled
/// - 0xP000B005: TimedOut
#[derive(Debug)]
pub enum MemoryError {
    /// [0xP000B001] 权限错误。
    Permission(PermissionError),

    /// [0xP000B002] 无效输入。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000B003] IO 错误。
    Io {
        /// 错误上下文。
        context: String,
        /// 底层错误。
        source: io::Error,
    },

    /// [0xP000B004] 操作已取消。
    Cancelled,

    /// [0xP000B005] 操作已超时。
    TimedOut,
}

impl Display for MemoryError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            MemoryError::Permission(error) => write!(formatter, "[0xP000B001] {error}"),
            MemoryError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "[0xP000B002] {}",
                    t_with_params("memory.inputInvalid", &[("reason", reason)])
                )
            }
            MemoryError::Io { context, source } => {
                write!(formatter, "[0xP000B003] {context}：{source}")
            }
            MemoryError::Cancelled => {
                write!(formatter, "[0xP000B004] {}", t("memory.operationCancelled"))
            }
            MemoryError::TimedOut => {
                write!(formatter, "[0xP000B005] {}", t("memory.operationTimedOut"))
            }
        }
    }
}

impl Error for MemoryError {}

impl From<PermissionError> for MemoryError {
    fn from(value: PermissionError) -> Self {
        Self::Permission(value)
    }
}

impl MemoryError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            MemoryError::Permission(_) => "0xP000B001",
            MemoryError::InvalidInput { .. } => "0xP000B002",
            MemoryError::Io { .. } => "0xP000B003",
            MemoryError::Cancelled => "0xP000B004",
            MemoryError::TimedOut => "0xP000B005",
        }
    }
}
