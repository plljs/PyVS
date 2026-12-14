//! 带唯一错误码的 Slash 错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-slash 错误码范围：0xP000D001 - 0xP000D999

use std::error::Error;
use std::fmt::{Display, Formatter};

/// 带唯一错误码的 Slash 错误。
///
/// 错误码：
/// - 0xP000D001: InvalidInput
/// - 0xP000D002: NotFound
/// - 0xP000D003: PermissionDenied
/// - 0xP000D004: Cancelled
/// - 0xP000D005: TimedOut
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashError {
    /// [0xP000D001] 无效输入。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000D002] 命令不存在。
    NotFound {
        /// 命令名称。
        name: String,
    },

    /// [0xP000D003] 权限拒绝。
    PermissionDenied,

    /// [0xP000D004] 操作已取消。
    Cancelled,

    /// [0xP000D005] 操作已超时。
    TimedOut,
}

impl Display for SlashError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            SlashError::InvalidInput { reason } => {
                write!(formatter, "[0xP000D001] Slash 输入非法：{reason}")
            }
            SlashError::NotFound { name } => {
                write!(formatter, "[0xP000D002] Slash 命令不存在：{name}")
            }
            SlashError::PermissionDenied => formatter.write_str("[0xP000D003] Slash 权限拒绝"),
            SlashError::Cancelled => formatter.write_str("[0xP000D004] Slash 操作已取消"),
            SlashError::TimedOut => formatter.write_str("[0xP000D005] Slash 操作已超时"),
        }
    }
}

impl Error for SlashError {}

impl SlashError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            SlashError::InvalidInput { .. } => "0xP000D001",
            SlashError::NotFound { .. } => "0xP000D002",
            SlashError::PermissionDenied => "0xP000D003",
            SlashError::Cancelled => "0xP000D004",
            SlashError::TimedOut => "0xP000D005",
        }
    }
}
