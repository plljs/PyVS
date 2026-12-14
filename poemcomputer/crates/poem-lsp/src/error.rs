//! 带唯一错误码的 LSP 错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-lsp 错误码范围：0xP0009001 - 0xP0009999

use poem_i18n::{t, t_with_params};
use std::error::Error;
use std::fmt::{Display, Formatter};

/// 带唯一错误码的 LSP 错误。
///
/// 错误码：
/// - 0xP0009001: InvalidInput
/// - 0xP0009002: MethodNotFound
/// - 0xP0009003: Cancelled
/// - 0xP0009004: TimedOut
/// - 0xP0009005: ServerError
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspError {
    /// [0xP0009001] 无效输入。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP0009002] 方法不存在。
    MethodNotFound {
        /// 方法名称。
        method: String,
    },

    /// [0xP0009003] 请求已取消。
    Cancelled,

    /// [0xP0009004] 请求已超时。
    TimedOut,

    /// A valid JSON-RPC error response does not invalidate the connection.
    ServerError { code: i64, message: String },
}

impl Display for LspError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            LspError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("lsp.error.invalidInput", &[("reason", reason)])
                )
            }
            LspError::MethodNotFound { method } => {
                write!(
                    formatter,
                    "{}",
                    t_with_params("lsp.error.methodNotFound", &[("method", method)])
                )
            }
            LspError::Cancelled => formatter.write_str(&t("lsp.error.cancelled")),
            LspError::TimedOut => formatter.write_str(&t("lsp.error.timedOut")),
            LspError::ServerError { code, message } => {
                write!(formatter, "[0xP0009005] LSP server error {code}: {message}")
            }
        }
    }
}

impl Error for LspError {}

impl LspError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            LspError::InvalidInput { .. } => "0xP0009001",
            LspError::MethodNotFound { .. } => "0xP0009002",
            LspError::Cancelled => "0xP0009003",
            LspError::TimedOut => "0xP0009004",
            LspError::ServerError { .. } => "0xP0009005",
        }
    }

    pub(crate) fn invalidates_connection(&self) -> bool {
        matches!(self, Self::InvalidInput { .. } | Self::TimedOut)
    }
}
