//! 密钥错误类型，具有唯一错误码。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-secrets 错误码范围：0xP000R001 - 0xP000RFFF

use thiserror::Error;

/// 具有唯一错误码的密钥错误。
///
/// 错误码：
/// - 0xP000R001: NotFound
/// - 0xP000R002: AlreadyExists
/// - 0xP000R003: Encryption
/// - 0xP000R004: Decryption
/// - 0xP000R005: InvalidFormat
/// - 0xP000R006: NotSupported
/// - 0xP000R007: RotationFailed
/// - 0xP000R008: StorageError
#[derive(Debug, Error)]
pub enum SecretsError {
    /// [0xP000R001] 未找到密钥。
    #[error("[0xP000R001] Secret not found: {0}")]
    NotFound(String),

    /// [0xP000R002] 密钥已存在。
    #[error("[0xP000R002] Secret already exists: {0}")]
    AlreadyExists(String),

    /// [0xP000R003] 加密错误。
    #[error("[0xP000R003] Encryption error: {0}")]
    Encryption(String),

    /// [0xP000R004] 解密错误。
    #[error("[0xP000R004] Decryption error: {0}")]
    Decryption(String),

    /// [0xP000R005] 密钥格式无效。
    #[error("[0xP000R005] Invalid secret format: {0}")]
    InvalidFormat(String),

    /// [0xP000R006] 不支持的操作。
    #[error("[0xP000R006] Operation not supported: {0}")]
    NotSupported(String),

    /// [0xP000R007] 轮换失败。
    #[error("[0xP000R007] Rotation failed: {0}")]
    RotationFailed(String),

    /// [0xP000R008] 存储错误。
    #[error("[0xP000R008] Storage error: {0}")]
    StorageError(String),
}

pub type SecretsResult<T> = std::result::Result<T, SecretsError>;

impl SecretsError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            SecretsError::NotFound(_) => "0xP000R001",
            SecretsError::AlreadyExists(_) => "0xP000R002",
            SecretsError::Encryption(_) => "0xP000R003",
            SecretsError::Decryption(_) => "0xP000R004",
            SecretsError::InvalidFormat(_) => "0xP000R005",
            SecretsError::NotSupported(_) => "0xP000R006",
            SecretsError::RotationFailed(_) => "0xP000R007",
            SecretsError::StorageError(_) => "0xP000R008",
        }
    }
}
