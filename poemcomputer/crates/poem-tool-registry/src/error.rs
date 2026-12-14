//! 工具注册表错误类型，具有唯一错误码。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-tool-registry 的错误码：0xP000M001 - 0xP000MFFF

use thiserror::Error;

/// 注册表错误，具有唯一错误码。
///
/// 错误码：
/// - 0xP000M001: ToolNotFound
/// - 0xP000M002: VersionNotFound
/// - 0xP000M003: VersionExists
/// - 0xP000M004: NoActiveVersion
/// - 0xP000M005: DependencyFailed
/// - 0xP000M006: PermissionDenied
/// - 0xP000M007: InvalidDefinition
#[derive(Debug, Error)]
pub enum RegistryError {
    /// [0xP000M001] 工具未找到。
    #[error("[0xP000M001] Tool not found: {0}")]
    ToolNotFound(String),

    /// [0xP000M002] 工具版本未找到。
    #[error("[0xP000M002] Tool version not found: {0}@{1}")]
    VersionNotFound(String, String),

    /// [0xP000M003] 工具版本已存在。
    #[error("[0xP000M003] Tool version already exists: {0}@{1}")]
    VersionExists(String, String),

    /// [0xP000M004] 工具没有活跃版本。
    #[error("[0xP000M004] No active version for tool: {0}")]
    NoActiveVersion(String),

    /// [0xP000M005] 依赖解析失败。
    #[error("[0xP000M005] Dependency resolution failed: {0}")]
    DependencyFailed(String),

    /// [0xP000M006] 权限被拒绝。
    #[error("[0xP000M006] Permission denied: {0}")]
    PermissionDenied(String),

    /// [0xP000M007] 工具定义无效。
    #[error("[0xP000M007] Invalid tool definition: {0}")]
    InvalidDefinition(String),
}

pub type RegistryResult<T> = std::result::Result<T, RegistryError>;

impl RegistryError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            RegistryError::ToolNotFound(_) => "0xP000M001",
            RegistryError::VersionNotFound(_, _) => "0xP000M002",
            RegistryError::VersionExists(_, _) => "0xP000M003",
            RegistryError::NoActiveVersion(_) => "0xP000M004",
            RegistryError::DependencyFailed(_) => "0xP000M005",
            RegistryError::PermissionDenied(_) => "0xP000M006",
            RegistryError::InvalidDefinition(_) => "0xP000M007",
        }
    }
}
