//! 带唯一错误码的任务错误类型。
//!
//! 稳定错误码格式：[0xP000GXXX]。
//!
//! 这些值是命名空间标识符，不是十六进制整数。保留历史 `0xP` 前缀，
//! 因为调用方会持久化并比较完整字符串。
//! poem-task 错误码范围：0xP000G001 - 0xP000G006。
//! G 命名空间防止与其他 crate 错误域冲突。

use poem_i18n::{t, t_with_params};
use std::error::Error;
use std::fmt::{Display, Formatter};

/// 带唯一错误码的任务错误。
///
/// 错误码：
/// - 0xP000G001: InvalidInput
/// - 0xP000G002: NotFound
/// - 0xP000G003: Cancelled
/// - 0xP000G004: TimedOut
/// - 0xP000G005: DependencyNotMet
/// - 0xP000G006: Storage
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskError {
    /// [0xP000G001] 无效输入。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000G002] 任务不存在。
    NotFound {
        /// 任务 ID。
        id: String,
    },

    /// [0xP000G003] 操作已取消。
    Cancelled,

    /// [0xP000G004] 操作已超时。
    TimedOut,

    /// [0xP000G005] 依赖未满足。
    DependencyNotMet,

    /// [0xP000G006] 存储错误。
    Storage {
        /// 错误原因。
        reason: String,
    },
}

impl Display for TaskError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            TaskError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "[0xP000G001] {}",
                    t_with_params("task.error.invalidInput", &[("reason", reason)])
                )
            }
            TaskError::NotFound { id } => {
                write!(
                    formatter,
                    "[0xP000G002] {}",
                    t_with_params("task.error.notFound", &[("id", id)])
                )
            }
            TaskError::Cancelled => {
                write!(formatter, "[0xP000G003] {}", t("task.error.cancelled"))
            }
            TaskError::TimedOut => {
                write!(formatter, "[0xP000G004] {}", t("task.error.timedOut"))
            }
            TaskError::DependencyNotMet => write!(
                formatter,
                "[0xP000G005] {}",
                t("task.error.dependencyNotMet")
            ),
            TaskError::Storage { reason } => {
                let message = t_with_params("task.error.storageFailed", &[("reason", reason)]);
                write!(formatter, "[0xP000G006] {message}")?;
                // Missing/incompatible locale entries must not hide storage
                // conflicts and the action required to resolve them.
                if !reason.is_empty() && !message.contains(reason) {
                    write!(formatter, ": {reason}")?;
                }
                Ok(())
            }
        }
    }
}

impl Error for TaskError {}

impl TaskError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            TaskError::InvalidInput { .. } => "0xP000G001",
            TaskError::NotFound { .. } => "0xP000G002",
            TaskError::Cancelled => "0xP000G003",
            TaskError::TimedOut => "0xP000G004",
            TaskError::DependencyNotMet => "0xP000G005",
            TaskError::Storage { .. } => "0xP000G006",
        }
    }
}
