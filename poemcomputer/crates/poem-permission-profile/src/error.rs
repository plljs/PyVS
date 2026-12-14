//! 带唯一错误码的权限配置错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-permission-profile 错误码范围：0xP000J001 - 0xP000JFFF

use thiserror::Error;

/// 带唯一错误码的权限配置错误。
///
/// 错误码：
/// - 0xP000J001: InvalidConfig
/// - 0xP000J002: NotFound
/// - 0xP000J003: Serialization
/// - 0xP000J004: Io
#[derive(Debug, Error)]
pub enum Error {
    /// [0xP000J001] 无效配置。
    #[error("[0xP000J001] Invalid configuration: {0}")]
    InvalidConfig(String),

    /// [0xP000J002] 配置不存在。
    #[error("[0xP000J002] Profile not found: {0}")]
    NotFound(String),

    /// [0xP000J003] 序列化错误。
    #[error("[0xP000J003] Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// [0xP000J004] IO 错误。
    #[error("[0xP000J004] IO error: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            Error::InvalidConfig(_) => "0xP000J001",
            Error::NotFound(_) => "0xP000J002",
            Error::Serialization(_) => "0xP000J003",
            Error::Io(_) => "0xP000J004",
        }
    }
}
