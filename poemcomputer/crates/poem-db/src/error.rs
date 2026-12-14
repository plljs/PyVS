//! 带唯一错误代码的数据库错误类型。
//!
//! 错误代码格式：[0xP000XXXX]
//! poem-db 的错误代码：0xP000I001 - 0xP000IFFF

use thiserror::Error;

/// 带唯一错误代码的数据库错误。
///
/// 错误代码：
/// - 0xP000I001: Sqlite
/// - 0xP000I002: SqliteSync
/// - 0xP000I003: Migration
/// - 0xP000I004: InvalidInput
/// - 0xP000I005: ThreadNotFound
/// - 0xP000I006: GoalNotFound
/// - 0xP000I007: MemoryNotFound
/// - 0xP000I008: Serialization
/// - 0xP000I009: Io
/// - 0xP000I010: Path
/// - 0xP000I011: Connection
/// - 0xP000I012: Pool
/// - 0xP000I013: Timeout
/// - 0xP000I014: Transaction
/// - 0xP000I016: Other
#[derive(Debug, Error)]
pub enum DatabaseError {
    /// [0xP000I001] SQLite 错误（异步）。
    #[cfg(feature = "sqlite-async")]
    #[error("[0xP000I001] SQLite error: {0}")]
    Sqlite(#[from] sqlx::Error),

    /// [0xP000I003] 迁移错误。
    #[error("[0xP000I003] Migration error: {0}")]
    Migration(String),

    /// [0xP000I004] 输入无效。
    #[error("[0xP000I004] Invalid input: {0}")]
    InvalidInput(String),

    /// [0xP000I005] 未找到线程。
    #[error("[0xP000I005] Thread not found: {0}")]
    ThreadNotFound(String),

    /// [0xP000I006] 未找到目标。
    #[error("[0xP000I006] Goal not found: {0}")]
    GoalNotFound(String),

    /// [0xP000I007] 未找到记忆。
    #[error("[0xP000I007] Memory not found: {0}")]
    MemoryNotFound(String),

    /// [0xP000I008] 序列化错误。
    #[error("[0xP000I008] Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),

    /// [0xP000I009] IO 错误。
    #[error("[0xP000I009] IO error: {0}")]
    Io(#[from] std::io::Error),

    /// [0xP000I010] 路径错误。
    #[error("[0xP000I010] Invalid path: {0}")]
    Path(String),

    /// [0xP000I011] 连接错误。
    #[error("[0xP000I011] Connection error: {0}")]
    Connection(String),

    /// [0xP000I012] 连接池错误。
    #[error("[0xP000I012] Pool error: {0}")]
    Pool(String),

    /// [0xP000I013] 超时错误。
    #[error("[0xP000I013] Timeout: {0}")]
    Timeout(String),

    /// [0xP000I014] 事务错误。
    #[error("[0xP000I014] Transaction error: {0}")]
    Transaction(String),

    /// [0xP000I016] 通用错误。
    #[error("[0xP000I016] {0}")]
    Other(String),
}

pub type DatabaseResult<T> = Result<T, DatabaseError>;

impl DatabaseError {
    /// 使用消息创建“其他”错误。
    pub fn msg(msg: impl Into<String>) -> Self {
        DatabaseError::Other(msg.into())
    }

    /// 检查是否为“未找到”错误。
    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            DatabaseError::ThreadNotFound(_)
                | DatabaseError::GoalNotFound(_)
                | DatabaseError::MemoryNotFound(_)
        )
    }

    /// 检查是否为连接错误。
    pub fn is_connection_error(&self) -> bool {
        matches!(
            self,
            DatabaseError::Connection(_) | DatabaseError::Pool(_) | DatabaseError::Timeout(_)
        )
    }

    /// 获取错误代码。
    pub fn error_code(&self) -> &'static str {
        match self {
            #[cfg(feature = "sqlite-async")]
            DatabaseError::Sqlite(_) => "0xP000I001",
            DatabaseError::Migration(_) => "0xP000I003",
            DatabaseError::InvalidInput(_) => "0xP000I004",
            DatabaseError::ThreadNotFound(_) => "0xP000I005",
            DatabaseError::GoalNotFound(_) => "0xP000I006",
            DatabaseError::MemoryNotFound(_) => "0xP000I007",
            DatabaseError::Serialization(_) => "0xP000I008",
            DatabaseError::Io(_) => "0xP000I009",
            DatabaseError::Path(_) => "0xP000I010",
            DatabaseError::Connection(_) => "0xP000I011",
            DatabaseError::Pool(_) => "0xP000I012",
            DatabaseError::Timeout(_) => "0xP000I013",
            DatabaseError::Transaction(_) => "0xP000I014",
            DatabaseError::Other(_) => "0xP000I016",
        }
    }
}

#[cfg(feature = "sqlite-async")]
impl From<sqlx::migrate::MigrateError> for DatabaseError {
    fn from(err: sqlx::migrate::MigrateError) -> Self {
        DatabaseError::Migration(err.to_string())
    }
}
