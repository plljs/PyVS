//! 带唯一错误代码的 Web 工具错误类型。
//!
//! 错误代码格式：[0xP000XXXX]
//! poem-web 的错误代码：0xP000H001 - 0xP000H999

use poem_i18n::{t, t_with_params};
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::io;

/// 带唯一错误代码的 Web 工具错误。
///
/// 错误代码：
/// - 0xP000H001: InvalidInput
/// - 0xP000H002: Io
/// - 0xP000H003: HttpStatus
/// - 0xP000H004: EgressBlocked
/// - 0xP000H005: DomainBlocked
/// - 0xP000H006: DomainCheckFailed
/// - 0xP000H007: ResponseTooLarge
/// - 0xP000H008: RedirectLimit
/// - 0xP000H009: TlsUnavailable
/// - 0xP000H010: Cancelled
/// - 0xP000H011: TimedOut
#[derive(Debug)]
pub enum WebError {
    /// [0xP000H001] 输入无效。
    InvalidInput {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000H002] IO 错误。
    Io {
        /// 错误上下文。
        context: String,
        /// 底层错误。
        source: io::Error,
    },

    /// [0xP000H003] HTTP 状态错误。
    HttpStatus {
        /// 状态码。
        status_code: u16,
        /// 原因短语。
        reason: String,
    },

    /// [0xP000H004] 出站访问被阻止。
    EgressBlocked {
        /// 被阻止的域名。
        domain: String,
    },

    /// [0xP000H005] 域名被阻止。
    DomainBlocked {
        /// 被阻止的域名。
        domain: String,
    },

    /// [0xP000H006] 域名检查失败。
    DomainCheckFailed {
        /// 检查失败的域名。
        domain: String,
    },

    /// [0xP000H007] 响应过大。
    ResponseTooLarge {
        /// 最大字节数。
        max_bytes: usize,
    },

    /// [0xP000H008] 重定向次数超限。
    RedirectLimit {
        /// 最大重定向次数。
        max_redirects: usize,
    },

    /// [0xP000H009] TLS 不可用。
    TlsUnavailable {
        /// 错误原因。
        reason: String,
    },

    /// [0xP000H010] 请求已取消。
    Cancelled,

    /// [0xP000H011] Request timed out.
    TimedOut,
}

impl Display for WebError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            WebError::InvalidInput { reason } => {
                write!(
                    formatter,
                    "[0xP000H001] {}",
                    t_with_params("web.inputInvalid", &[("reason", reason)])
                )
            }
            WebError::Io { context, source } => {
                write!(formatter, "[0xP000H002] {context}：{source}")
            }
            WebError::HttpStatus {
                status_code,
                reason,
            } => {
                write!(
                    formatter,
                    "[0xP000H003] {}",
                    t_with_params(
                        "web.httpStatusAbnormal",
                        &[
                            ("status_code", &status_code.to_string()),
                            ("reason", reason)
                        ]
                    )
                )
            }
            WebError::EgressBlocked { domain } => {
                let message = serde_json::json!({
                    "error_code": "0xP000H004",
                    "error_type": "EGRESS_BLOCKED",
                    "domain": domain,
                    "message": format!("Access to {domain} is blocked by the network egress proxy."),
                });
                write!(formatter, "{message}")
            }
            WebError::DomainBlocked { domain } => {
                write!(
                    formatter,
                    "[0xP000H005] Poem Code is unable to fetch from {domain}"
                )
            }
            WebError::DomainCheckFailed { domain } => {
                write!(
                    formatter,
                    "[0xP000H006] Unable to verify if domain {domain} is safe to fetch. The domain-check service was unavailable or returned an invalid response; this is not a blocked-domain verdict. Check network/proxy access to the configured domain-check service."
                )
            }
            WebError::ResponseTooLarge { max_bytes } => {
                write!(
                    formatter,
                    "[0xP000H007] {}",
                    t_with_params(
                        "web.responseExceeded",
                        &[("max_bytes", &max_bytes.to_string())]
                    )
                )
            }
            WebError::RedirectLimit { max_redirects } => {
                write!(
                    formatter,
                    "[0xP000H008] {}",
                    t_with_params(
                        "web.redirectExceeded",
                        &[("max_redirects", &max_redirects.to_string())]
                    )
                )
            }
            WebError::TlsUnavailable { reason } => {
                write!(
                    formatter,
                    "[0xP000H009] {}",
                    t_with_params("web.tlsUnavailable", &[("reason", reason)])
                )
            }
            WebError::Cancelled => write!(formatter, "[0xP000H010] {}", t("web.requestCancelled")),
            WebError::TimedOut => write!(formatter, "[0xP000H011] {}", t("web.requestTimedOut")),
        }
    }
}

impl Error for WebError {}

impl WebError {
    /// 获取错误代码。
    pub fn error_code(&self) -> &'static str {
        match self {
            WebError::InvalidInput { .. } => "0xP000H001",
            WebError::Io { .. } => "0xP000H002",
            WebError::HttpStatus { .. } => "0xP000H003",
            WebError::EgressBlocked { .. } => "0xP000H004",
            WebError::DomainBlocked { .. } => "0xP000H005",
            WebError::DomainCheckFailed { .. } => "0xP000H006",
            WebError::ResponseTooLarge { .. } => "0xP000H007",
            WebError::RedirectLimit { .. } => "0xP000H008",
            WebError::TlsUnavailable { .. } => "0xP000H009",
            WebError::Cancelled => "0xP000H010",
            WebError::TimedOut => "0xP000H011",
        }
    }
}
