//! PoemAI 搜索工具模块。
//!
//! 提供Glob和Grep搜索功能。
//!
//! 文件名称：error.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 带唯一错误码的搜索错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-search 的错误码：0xP0007001 - 0xP0007999

use poem_i18n::{t, t_with_params};
use poem_permission::PermissionError;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io;

/// 带唯一错误码的搜索错误。
///
/// 错误码：
/// - 0xP0007001: Permission
/// - 0xP0007002: Io
/// - 0xP0007003: InvalidInput
/// - 0xP0007004: Cancelled
/// - 0xP0007005: TimedOut
#[derive(Debug)]
pub enum SearchError {
    /// [0xP0007001] 权限错误。
    Permission(PermissionError),

    /// [0xP0007002] IO 错误。
    Io {
        /// 错误上下文。
        context: String,
        /// 底层 IO 错误。
        source: io::Error,
    },

    /// [0xP0007003] 无效输入。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0007004] 搜索已取消。
    Cancelled,

    /// [0xP0007005] 搜索已超时。
    TimedOut,
}

impl Display for SearchError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            SearchError::Permission(error) => write!(formatter, "[0xP0007001] {error}"),
            SearchError::Io { context, source } => {
                write!(formatter, "[0xP0007002] {context}：{source}")
            }
            SearchError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "[0xP0007003] {}",
                    t_with_params("search.inputInvalid", &[("reason", reason)])
                )
            }
            SearchError::Cancelled => write!(formatter, "[0xP0007004] {}", t("search.cancelled")),
            SearchError::TimedOut => write!(formatter, "[0xP0007005] {}", t("search.timedOut")),
        }
    }
}

impl Error for SearchError {}

impl From<PermissionError> for SearchError {
    fn from(value: PermissionError) -> Self {
        Self::Permission(value)
    }
}

impl SearchError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            SearchError::Permission(_) => "0xP0007001",
            SearchError::Io { .. } => "0xP0007002",
            SearchError::InvalidInput { .. } => "0xP0007003",
            SearchError::Cancelled => "0xP0007004",
            SearchError::TimedOut => "0xP0007005",
        }
    }
}
