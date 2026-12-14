//! 带唯一错误码的远程错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-remote 的错误码：0xP000E001 - 0xP000E999

use poem_i18n::t_with_params;
use std::error::Error;
use std::fmt::{Display, Formatter};

/// 带唯一错误码的远程错误。
///
/// 错误码：
/// - 0xP000E001: InvalidInput
/// - 0xP000E002: PermissionDenied
/// - 0xP000E003: Cancelled
/// - 0xP000E004: TimedOut
/// - 0xP000E005: Disconnected
/// - 0xP000E006: ConnectionFailed
/// - 0xP000E007: AuthFailed
/// - 0xP000E008: ReconnectFailed
/// - 0xP000E009: SessionNotFound
/// - 0xP000E010: ServerError
/// - 0xP000E011: NetworkDenied
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteError {
    /// [0xP000E001] 无效输入。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000E002] 权限被拒绝。
    PermissionDenied,

    /// [0xP000E003] 操作已取消。
    Cancelled,

    /// [0xP000E004] 操作超时。
    TimedOut,

    /// [0xP000E005] 未连接。
    Disconnected,

    /// [0xP000E006] 连接失败。
    ConnectionFailed {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000E007] 认证失败。
    AuthFailed {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000E008] 重连失败。
    ReconnectFailed,

    /// [0xP000E009] 会话未找到。
    SessionNotFound {
        /// 会话 ID。
        session_id: String,
    },

    /// [0xP000E010] 服务器错误。
    ServerError {
        /// HTTP 状态码。
        status: u16,
        /// 错误消息。
        message: String,
    },

    /// [0xP000E011] 网络沙箱拒绝出站。
    NetworkDenied {
        /// 被拒绝的域名。
        domain: String,
    },
}

impl Display for RemoteError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            RemoteError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "[0xP000E001] {}",
                    t_with_params("remote.invalidInput", &[("reason", reason)])
                )
            }
            RemoteError::PermissionDenied => {
                write!(
                    formatter,
                    "[0xP000E002] {}",
                    t_with_params("remote.permissionDenied", &[])
                )
            }
            RemoteError::Cancelled => {
                write!(
                    formatter,
                    "[0xP000E003] {}",
                    t_with_params("remote.operationCancelled", &[])
                )
            }
            RemoteError::TimedOut => {
                write!(
                    formatter,
                    "[0xP000E004] {}",
                    t_with_params("remote.operationTimedOut", &[])
                )
            }
            RemoteError::Disconnected => {
                write!(
                    formatter,
                    "[0xP000E005] {}",
                    t_with_params("remote.notConnected", &[])
                )
            }
            RemoteError::ConnectionFailed { reason } => {
                write!(
                    formatter,
                    "[0xP000E006] {}",
                    t_with_params("remote.connectionFailed", &[("reason", reason)])
                )
            }
            RemoteError::AuthFailed { reason } => {
                write!(
                    formatter,
                    "[0xP000E007] {}",
                    t_with_params("remote.authFailed", &[("reason", reason)])
                )
            }
            RemoteError::ReconnectFailed => {
                write!(
                    formatter,
                    "[0xP000E008] {}",
                    t_with_params("remote.reconnectAbandoned", &[])
                )
            }
            RemoteError::SessionNotFound { session_id } => {
                write!(
                    formatter,
                    "[0xP000E009] {}",
                    t_with_params("remote.sessionNotFound", &[("sessionId", session_id)])
                )
            }
            RemoteError::ServerError { status, message } => {
                write!(
                    formatter,
                    "[0xP000E010] {}",
                    t_with_params(
                        "remote.serverError",
                        &[("status", &status.to_string()), ("message", message)]
                    )
                )
            }
            RemoteError::NetworkDenied { domain } => {
                write!(
                    formatter,
                    "[0xP000E011] {}",
                    t_with_params("remote.networkSandboxDenied", &[("domain", domain)])
                )
            }
        }
    }
}

impl Error for RemoteError {}

impl RemoteError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            RemoteError::InvalidInput { .. } => "0xP000E001",
            RemoteError::PermissionDenied => "0xP000E002",
            RemoteError::Cancelled => "0xP000E003",
            RemoteError::TimedOut => "0xP000E004",
            RemoteError::Disconnected => "0xP000E005",
            RemoteError::ConnectionFailed { .. } => "0xP000E006",
            RemoteError::AuthFailed { .. } => "0xP000E007",
            RemoteError::ReconnectFailed => "0xP000E008",
            RemoteError::SessionNotFound { .. } => "0xP000E009",
            RemoteError::ServerError { .. } => "0xP000E010",
            RemoteError::NetworkDenied { .. } => "0xP000E011",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_display() {
        assert!(
            RemoteError::InvalidInput {
                reason: "test".to_string()
            }
            .to_string()
            .starts_with("[0xP000E001]")
        );
        assert!(
            RemoteError::PermissionDenied
                .to_string()
                .starts_with("[0xP000E002]")
        );
        assert!(
            RemoteError::Cancelled
                .to_string()
                .starts_with("[0xP000E003]")
        );
        assert!(
            RemoteError::TimedOut
                .to_string()
                .starts_with("[0xP000E004]")
        );
        assert!(
            RemoteError::Disconnected
                .to_string()
                .starts_with("[0xP000E005]")
        );
    }

    #[test]
    fn error_display_new_variants() {
        assert!(
            RemoteError::ConnectionFailed {
                reason: "timeout".to_string()
            }
            .to_string()
            .starts_with("[0xP000E006]")
        );
        assert!(
            RemoteError::AuthFailed {
                reason: "401".to_string()
            }
            .to_string()
            .starts_with("[0xP000E007]")
        );
        assert!(
            RemoteError::ReconnectFailed
                .to_string()
                .starts_with("[0xP000E008]")
        );
        assert!(
            RemoteError::SessionNotFound {
                session_id: "sess-1".to_string()
            }
            .to_string()
            .starts_with("[0xP000E009]")
        );
        assert!(
            RemoteError::ServerError {
                status: 500,
                message: "Internal Error".to_string()
            }
            .to_string()
            .starts_with("[0xP000E010]")
        );
    }

    #[test]
    fn error_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RemoteError>();
    }
}
