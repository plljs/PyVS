//! 配置中心错误类型，包含唯一错误码。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-config-center 错误码范围：0xP000N001 - 0xP000NFFF

use crate::primitives::ConfigValidationError;
use thiserror::Error;

/// 配置错误，包含唯一错误码。
///
/// 错误码：
/// - 0xP000N001: FileRead
/// - 0xP000N002: Parse
/// - 0xP000N003: Validation
/// - 0xP000N004: Watch
/// - 0xP000N005: KeyNotFound
/// - 0xP000N006: InvalidValue
/// - 0xP000N007: ValidationError
#[derive(Debug, Error)]
pub enum ConfigError {
    /// [0xP000N001] 配置文件读取错误。
    #[error("[0xP000N001] Configuration file read error: {0} - {1}")]
    FileRead(String, String),

    /// [0xP000N002] 配置解析错误。
    #[error("[0xP000N002] Configuration parse error: {0} - {1}")]
    Parse(String, String),

    /// [0xP000N003] 配置验证错误。
    #[error("[0xP000N003] Configuration validation error: {0}")]
    Validation(String),

    /// [0xP000N004] 配置监视错误。
    #[error("[0xP000N004] Configuration watch error: {0}")]
    Watch(String),

    /// [0xP000N005] 配置键未找到。
    #[error("[0xP000N005] Configuration key not found: {0}")]
    KeyNotFound(String),

    /// [0xP000N006] 无效的配置值。
    #[error("[0xP000N006] Invalid configuration value: {0}")]
    InvalidValue(String),

    /// [0xP000N007] 验证错误。
    #[error("[0xP000N007] {0}")]
    ValidationError(#[from] ConfigValidationError),
}

pub type ConfigResult<T> = std::result::Result<T, ConfigError>;

impl ConfigError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            ConfigError::FileRead(_, _) => "0xP000N001",
            ConfigError::Parse(_, _) => "0xP000N002",
            ConfigError::Validation(_) => "0xP000N003",
            ConfigError::Watch(_) => "0xP000N004",
            ConfigError::KeyNotFound(_) => "0xP000N005",
            ConfigError::InvalidValue(_) => "0xP000N006",
            ConfigError::ValidationError(_) => "0xP000N007",
        }
    }
}
