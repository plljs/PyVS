//! 带有唯一错误码的指标错误类型。
//!
//! 错误码格式：[0xP000XXXX]
//! poem-metrics 的错误码：0xP000P001 - 0xP000PFFF

use thiserror::Error;

/// 带有唯一错误码的指标错误。
///
/// 错误码：
/// - 0xP000P001: MetricNotFound
/// - 0xP000P002: AlreadyRegistered
/// - 0xP000P003: InvalidName
/// - 0xP000P004: InvalidLabel
/// - 0xP000P005: ExportError
#[derive(Debug, Error)]
pub enum MetricsError {
    /// [0xP000P001] 未找到指标。
    #[error("[0xP000P001] Metric not found: {0}")]
    MetricNotFound(String),

    /// [0xP000P002] 指标已注册。
    #[error("[0xP000P002] Metric already registered: {0}")]
    AlreadyRegistered(String),

    /// [0xP000P003] 无效的指标名称。
    #[error("[0xP000P003] Invalid metric name: {0}")]
    InvalidName(String),

    /// [0xP000P004] 无效的标签。
    #[error("[0xP000P004] Invalid label: {0}")]
    InvalidLabel(String),

    /// [0xP000P005] 导出错误。
    #[error("[0xP000P005] Export error: {0}")]
    ExportError(String),
}

pub type MetricsResult<T> = std::result::Result<T, MetricsError>;

impl MetricsError {
    /// 获取错误码。
    pub fn error_code(&self) -> &'static str {
        match self {
            MetricsError::MetricNotFound(_) => "0xP000P001",
            MetricsError::AlreadyRegistered(_) => "0xP000P002",
            MetricsError::InvalidName(_) => "0xP000P003",
            MetricsError::InvalidLabel(_) => "0xP000P004",
            MetricsError::ExportError(_) => "0xP000P005",
        }
    }
}
