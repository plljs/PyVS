//! 缓存错误类型模块。
//!
//! 定义具有唯一错误码的缓存错误类型。
//! 错误码格式：[0xP000XXXX]
//! poem-cache错误码范围：0xP000O001 - 0xP000OFFF
//!
//! 文件名称：error.rs
//! 作者：JensenLi
//! 时间：2026/6

use thiserror::Error;

/// 缓存错误枚举类型。
///
/// 每种错误都有唯一的错误码标识：
/// - 0xP000O001: Disk（磁盘错误）
/// - 0xP000O002: Serialization（序列化错误）
/// - 0xP000O003: Deserialization（反序列化错误）
/// - 0xP000O004: InvalidKey（无效键）
/// - 0xP000O005: CacheFull（缓存已满）
/// - 0xP000O006: Expired（已过期）
/// - 0xP000O007: NotFound（未找到）
#[derive(Debug, Error)]
pub enum CacheError {
    /// [0xP000O001] 磁盘错误。
    #[error("[0xP000O001] Disk error: {0}")]
    Disk(String),

    /// [0xP000O002] 序列化错误。
    #[error("[0xP000O002] Serialization error: {0}")]
    Serialization(String),

    /// [0xP000O003] 反序列化错误。
    #[error("[0xP000O003] Deserialization error: {0}")]
    Deserialization(String),

    /// [0xP000O004] 无效缓存键。
    #[error("[0xP000O004] Invalid cache key: {0}")]
    InvalidKey(String),

    /// [0xP000O005] 缓存已满。
    #[error("[0xP000O005] Cache full: max entries exceeded")]
    CacheFull,

    /// [0xP000O006] 条目已过期。
    #[error("[0xP000O006] Entry expired")]
    Expired,

    /// [0xP000O007] 未找到。
    #[error("[0xP000O007] Not found")]
    NotFound,
}

/// 缓存操作结果类型。
pub type CacheResult<T> = std::result::Result<T, CacheError>;

impl CacheError {
    /// 获取错误码。
    ///
    /// # 返回值
    /// 返回对应错误的错误码字符串
    pub fn error_code(&self) -> &'static str {
        match self {
            CacheError::Disk(_) => "0xP000O001",
            CacheError::Serialization(_) => "0xP000O002",
            CacheError::Deserialization(_) => "0xP000O003",
            CacheError::InvalidKey(_) => "0xP000O004",
            CacheError::CacheFull => "0xP000O005",
            CacheError::Expired => "0xP000O006",
            CacheError::NotFound => "0xP000O007",
        }
    }
}
