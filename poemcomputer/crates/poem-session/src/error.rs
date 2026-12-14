//! PoemAI 会话管理模块。
//!
//! 提供会话存储、状态持久化和会话生命周期管理。
//!
//! 文件名称：error.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 会话错误类型，具有唯一错误码。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-session 错误码范围：0xP0005001 - 0xP0005999

use poem_i18n::t_with_params;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io;

/// 会话错误，具有唯一错误码。
///
/// 错误码：
/// - 0xP0005001: InvalidInput
/// - 0xP0005002: Io
#[derive(Debug)]
pub enum SessionError {
    /// [0xP0005001] 无效的会话输入。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0005002] IO 错误。
    Io {
        /// 错误上下文。
        context: String,
        /// 底层 IO 错误。
        source: io::Error,
    },
}

impl SessionError {
    /// 创建 IO 错误。
    pub fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }
}

impl Display for SessionError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "[0xP0005001] {}",
                    t_with_params("session.invalidInput", &[("reason", reason)])
                )
            }
            SessionError::Io { context, source } => {
                write!(formatter, "[0xP0005002] {}: {}", context, source)
            }
        }
    }
}

impl Error for SessionError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            SessionError::Io { source, .. } => Some(source),
            SessionError::InvalidInput { .. } => None,
        }
    }
}

impl SessionError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            SessionError::InvalidInput { .. } => "0xP0005001",
            SessionError::Io { .. } => "0xP0005002",
        }
    }
}
