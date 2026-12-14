//! app-server 错误类型。

use poem_i18n::t_with_params;
use std::fmt::{Display, Formatter};
use thiserror::Error;

/// app-server 运行错误。
///
/// 错误码占用 poem-app-server 专属范围 0xP000K001–0xP000K003。每个变体在
/// `Display` 展示串中内联错误码，并由 `error_code()` 返回同一稳定字符串，
/// 与其它 crate 的错误类型约定保持一致。
#[derive(Debug, Error)]
pub enum AppServerError {
    /// 消息序列化失败。
    Serialize {
        /// 失败原因。
        reason: String,
    },

    /// IO 读写失败。
    Io {
        /// 失败原因。
        reason: String,
    },

    /// 查询执行失败。
    QueryFailed {
        /// 失败原因。
        reason: String,
    },
}

impl Display for AppServerError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            AppServerError::Serialize { reason } => write!(
                formatter,
                "[{}] {}",
                self.error_code(),
                t_with_params("appServer.error.serializeFailed", &[("reason", reason)])
            ),
            AppServerError::Io { reason } => write!(
                formatter,
                "[{}] {}",
                self.error_code(),
                t_with_params("appServer.error.ioFailed", &[("reason", reason)])
            ),
            AppServerError::QueryFailed { reason } => write!(
                formatter,
                "[{}] {}",
                self.error_code(),
                t_with_params("appServer.error.queryFailed", &[("reason", reason)])
            ),
        }
    }
}

impl AppServerError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            AppServerError::Serialize { .. } => "0xP000K001",
            AppServerError::Io { .. } => "0xP000K002",
            AppServerError::QueryFailed { .. } => "0xP000K003",
        }
    }
}

#[cfg(test)]
mod error_code_tests {
    use super::*;

    #[test]
    fn error_codes_are_stable_unique_and_match_display() {
        let cases = [
            (
                AppServerError::Serialize { reason: "x".into() },
                "0xP000K001",
            ),
            (AppServerError::Io { reason: "x".into() }, "0xP000K002"),
            (
                AppServerError::QueryFailed { reason: "x".into() },
                "0xP000K003",
            ),
        ];
        let mut seen = std::collections::HashSet::new();
        for (err, expected) in cases {
            assert_eq!(err.error_code(), expected);
            assert!(err.to_string().contains(expected));
            assert!(seen.insert(expected), "duplicate error code: {expected}");
        }
    }
}
