//! Bridge错误类型模块。
//!
//! 定义具有唯一错误码的Bridge错误类型。
//! 错误码格式：[0xP000XXXX]
//! poem-bridge错误码范围：0xP000U001 - 0xP000UFFF
//!
//! 文件名称：error.rs
//! 作者：JensenLi
//! 时间：2026/6

use thiserror::Error;

/// Bridge致命错误 - 不应重试。
#[derive(Debug, Error)]
pub struct BridgeFatalError {
    /// HTTP状态码。
    pub status: u16,
    /// 来自API的错误类型。
    pub error_type: Option<String>,
    /// 错误消息。
    pub message: String,
}

impl std::fmt::Display for BridgeFatalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[0xP000U001] Bridge致命错误 (状态 {}: {}): {}",
            self.status,
            self.error_type.as_deref().unwrap_or("unknown"),
            self.message
        )
    }
}

/// Bridge错误枚举类型。
///
/// 每种错误都有唯一的错误码标识：
/// - 0xP000U001: Fatal（致命错误）
/// - 0xP000U002: AuthFailed（认证失败）
/// - 0xP000U003: AccessDenied（访问拒绝）
/// - 0xP000U004: NotFound（资源不存在）
/// - 0xP000U005: SessionExpired（会话过期）
/// - 0xP000U006: RateLimited（速率限制）
/// - 0xP000U007: Network（网络错误）
/// - 0xP000U008: Serialization（序列化错误）
/// - 0xP000U009: Transport（传输错误）
/// - 0xP000U010: SessionRunner（会话运行器错误）
/// - 0xP000U011: Timeout（超时）
/// - 0xP000U012: Cancelled（取消）
/// - 0xP000U013: InvalidInput（输入无效）
/// - 0xP000U014: Internal（内部错误）
#[derive(Debug, Error)]
pub enum BridgeError {
    /// [0xP000U001] 致命错误 - 不重试。
    #[error("[0xP000U001] Fatal error: {0}")]
    Fatal(BridgeFatalError),

    /// [0xP000U002] 认证失败 (401)。
    #[error("[0xP000U002] Authentication failed: {0}")]
    AuthFailed(String),

    /// [0xP000U003] 访问拒绝 (403)。
    #[error("[0xP000U003] Access denied: {0}")]
    AccessDenied(String),

    /// [0xP000U004] 资源不存在 (404)。
    #[error("[0xP000U004] Resource not found: {0}")]
    NotFound(String),

    /// [0xP000U005] 会话过期 (410)。
    #[error("[0xP000U005] Session expired: {0}")]
    SessionExpired(String),

    /// [0xP000U006] 速率限制 (429)。
    #[error("[0xP000U006] Rate limited, retry after {0} seconds")]
    RateLimited(u64),

    /// [0xP000U007] 网络错误。
    #[error("[0xP000U007] Network error: {0}")]
    Network(String),

    /// [0xP000U008] 序列化错误。
    #[error("[0xP000U008] Serialization error: {0}")]
    Serialization(String),

    /// [0xP000U009] 传输错误。
    #[error("[0xP000U009] Transport error: {0}")]
    Transport(String),

    /// [0xP000U010] 会话运行器错误。
    #[error("[0xP000U010] Session runner error: {0}")]
    SessionRunner(String),

    /// [0xP000U011] 超时。
    #[error("[0xP000U011] Timeout after {0}ms")]
    Timeout(u64),

    /// [0xP000U012] 取消。
    #[error("[0xP000U012] Operation cancelled")]
    Cancelled,

    /// [0xP000U013] 输入无效。
    #[error("[0xP000U013] Invalid input: {0}")]
    InvalidInput(String),

    /// [0xP000U014] 内部错误。
    #[error("[0xP000U014] Internal error: {0}")]
    Internal(String),
}

impl BridgeError {
    /// 检查是否应触发OAuth重试。
    pub fn should_retry_oauth(&self) -> bool {
        matches!(self, BridgeError::AuthFailed(_))
    }

    /// 检查是否可重试。
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            BridgeError::Network(_) | BridgeError::RateLimited(_) | BridgeError::Timeout(_)
        )
    }

    /// 从HTTP状态创建错误。
    ///
    /// # 参数
    /// - `status`: HTTP状态码
    /// - `message`: 错误消息
    /// - `error_type`: 错误类型（可选）
    ///
    /// # 返回值
    /// 对应的BridgeError实例
    pub fn from_status(status: u16, message: String, error_type: Option<String>) -> Self {
        match status {
            401 => BridgeError::AuthFailed(message),
            403 => BridgeError::AccessDenied(message),
            404 => BridgeError::NotFound(message),
            410 => BridgeError::SessionExpired(message),
            429 => BridgeError::RateLimited(60),
            _ => BridgeError::Fatal(BridgeFatalError {
                status,
                error_type,
                message,
            }),
        }
    }

    /// 获取错误码。
    ///
    /// # 返回值
    /// 返回对应错误的错误码字符串
    pub fn error_code(&self) -> &'static str {
        match self {
            BridgeError::Fatal(_) => "0xP000U001",
            BridgeError::AuthFailed(_) => "0xP000U002",
            BridgeError::AccessDenied(_) => "0xP000U003",
            BridgeError::NotFound(_) => "0xP000U004",
            BridgeError::SessionExpired(_) => "0xP000U005",
            BridgeError::RateLimited(_) => "0xP000U006",
            BridgeError::Network(_) => "0xP000U007",
            BridgeError::Serialization(_) => "0xP000U008",
            BridgeError::Transport(_) => "0xP000U009",
            BridgeError::SessionRunner(_) => "0xP000U010",
            BridgeError::Timeout(_) => "0xP000U011",
            BridgeError::Cancelled => "0xP000U012",
            BridgeError::InvalidInput(_) => "0xP000U013",
            BridgeError::Internal(_) => "0xP000U014",
        }
    }
}

/// Bridge操作结果类型。
pub type BridgeResult<T> = std::result::Result<T, BridgeError>;
