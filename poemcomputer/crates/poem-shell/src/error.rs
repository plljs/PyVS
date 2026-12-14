//! PoemAI Shell执行工具模块。
//!
//! 提供Shell命令执行和脚本运行功能。
//!
//! 文件名称：error.rs
//! 作者：JensenLi
//! 时间：2026/6

//! 带唯一错误码的 Shell 错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-shell 错误码范围：0xP0008001 - 0xP0008999

use poem_i18n::{t, t_with_params};
use poem_permission::PermissionError;
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io;

/// 带唯一错误码的 Shell 错误。
///
/// 错误码：
/// - 0xP0008001: Permission
/// - 0xP0008002: InvalidInput
/// - 0xP0008003: Io
/// - 0xP0008004: TimedOut
/// - 0xP0008005: Cancelled
/// - 0xP0008006: SandboxUnavailable
/// - 0xP0008007: FilesystemPermission
#[derive(Debug)]
pub enum ShellError {
    /// [0xP0008001] 权限错误。
    Permission(PermissionError),

    /// [0xP0008002] 无效输入。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0008003] IO 错误。
    Io {
        /// 错误上下文。
        context: String,
        /// 底层错误。
        source: io::Error,
    },

    /// [0xP0008004] 进程已超时。
    TimedOut,

    /// [0xP0008005] 进程已取消。
    Cancelled,

    /// [0xP0008006] 沙箱必须但不可用。
    SandboxUnavailable {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0008007] 文件系统访问被沙箱阻止，用户授权后可重试。
    /// 此错误与无效输入故意区分，以便调用方显示权限提示。
    FilesystemPermission {
        /// 路径/后端诊断信息。
        reason: String,
    },
}

impl Display for ShellError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            ShellError::Permission(error) => write!(formatter, "[0xP0008001] {error}"),
            ShellError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "[0xP0008002] {}",
                    t_with_params("shell.inputInvalid", &[("reason", reason)])
                )
            }
            ShellError::Io { context, source } => {
                write!(formatter, "[0xP0008003] {context}：{source}")
            }
            ShellError::TimedOut => {
                write!(formatter, "[0xP0008004] {}", t("shell.executionTimedOut"))
            }
            ShellError::Cancelled => {
                write!(formatter, "[0xP0008005] {}", t("shell.executionCancelled"))
            }
            ShellError::SandboxUnavailable { reason } => {
                write!(
                    formatter,
                    "[0xP0008006] {}",
                    t_with_params("shell.sandboxUnavailable", &[("reason", reason)])
                )
            }
            ShellError::FilesystemPermission { reason } => {
                write!(
                    formatter,
                    "[0xP0008007] filesystem permission requires approval: {reason}"
                )
            }
        }
    }
}

impl Error for ShellError {}

impl From<PermissionError> for ShellError {
    fn from(value: PermissionError) -> Self {
        Self::Permission(value)
    }
}

impl ShellError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            ShellError::Permission(_) => "0xP0008001",
            ShellError::InvalidInput { .. } => "0xP0008002",
            ShellError::Io { .. } => "0xP0008003",
            ShellError::TimedOut => "0xP0008004",
            ShellError::Cancelled => "0xP0008005",
            ShellError::SandboxUnavailable { .. } => "0xP0008006",
            ShellError::FilesystemPermission { .. } => "0xP0008007",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ShellError;

    #[test]
    fn filesystem_permission_has_a_dedicated_retryable_code() {
        let error = ShellError::FilesystemPermission {
            reason: "GetNamedSecurityInfoW failed for C:\\workspace\\dependency.d.ts: 123"
                .to_string(),
        };

        assert_eq!(error.error_code(), "0xP0008007");
        let rendered = error.to_string();
        assert!(rendered.contains("requires approval"));
        assert!(!rendered.contains("0xP0008002"));
    }
}
