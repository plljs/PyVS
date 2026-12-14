//! PoemAI 文件工具模块。
//!
//! 提供文件读取、写入、编辑等核心文件操作功能。
//!
//! 文件名称：error.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 带唯一错误码的文件工具错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-file-tools 错误码范围：0xP0006001 - 0xP0006999

use poem_i18n::{t, t_with_params};
use poem_permission::PermissionError;
use poem_session::SessionError;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io;

/// 带唯一错误码的文件工具错误。
///
/// 错误码：
/// - 0xP0006001: Permission
/// - 0xP0006002: Session
/// - 0xP0006003: Io
/// - 0xP0006004: InvalidUtf8
/// - 0xP0006005: NonUniqueMatch
#[derive(Debug)]
pub enum FileToolError {
    /// [0xP0006001] 权限错误。
    Permission(PermissionError),

    /// [0xP0006002] 会话错误。
    Session(SessionError),

    /// [0xP0006003] IO 错误。
    Io {
        /// 错误上下文。
        context: String,
        /// 底层 IO 错误。
        source: io::Error,
    },

    /// [0xP0006004] 无效的 UTF-8。
    InvalidUtf8,

    /// [0xP0006005] 非唯一匹配。
    NonUniqueMatch {
        /// 匹配计数。
        count: usize,
    },
}

impl Display for FileToolError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            FileToolError::Permission(error) => write!(formatter, "[0xP0006001] {error}"),
            FileToolError::Session(error) => write!(formatter, "[0xP0006002] {error}"),
            FileToolError::Io { context, source } => {
                write!(formatter, "[0xP0006003] {context}：{source}")
            }
            FileToolError::InvalidUtf8 => {
                write!(formatter, "[0xP0006004] {}", t("fileTools.notUtf8"))
            }
            FileToolError::NonUniqueMatch { count } => {
                write!(
                    formatter,
                    "[0xP0006005] {}",
                    t_with_params(
                        "fileTools.editMatchCountNotOne",
                        &[("count", &count.to_string())]
                    )
                )
            }
        }
    }
}

impl Error for FileToolError {}

impl From<PermissionError> for FileToolError {
    fn from(value: PermissionError) -> Self {
        Self::Permission(value)
    }
}

impl From<SessionError> for FileToolError {
    fn from(value: SessionError) -> Self {
        Self::Session(value)
    }
}

impl FileToolError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            FileToolError::Permission(_) => "0xP0006001",
            FileToolError::Session(_) => "0xP0006002",
            FileToolError::Io { .. } => "0xP0006003",
            FileToolError::InvalidUtf8 => "0xP0006004",
            FileToolError::NonUniqueMatch { .. } => "0xP0006005",
        }
    }
}
