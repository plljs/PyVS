//! 带唯一错误代码的工作流错误类型。
//!
//! 错误代码格式：[0xP000XXXX]
//! poem-workflow 的错误代码：0xP000L001 - 0xP000LFFF

use thiserror::Error;

/// 带唯一错误代码的工作流错误。
///
/// 错误代码：
/// - 0xP000L001: TaskNotFound
/// - 0xP000L002: WorkflowNotFound
/// - 0xP000L003: CycleDetected
/// - 0xP000L004: TaskFailed
/// - 0xP000L005: Timeout
/// - 0xP000L006: Cancelled
/// - 0xP000L007: InvalidWorkflow
/// - 0xP000L008: Serialization
#[derive(Debug, Error)]
pub enum WorkflowError {
    /// [0xP000L001] 未找到任务。
    #[error("[0xP000L001] Task not found: {0}")]
    TaskNotFound(String),

    /// [0xP000L002] 未找到工作流。
    #[error("[0xP000L002] Workflow not found: {0}")]
    WorkflowNotFound(String),

    /// [0xP000L003] 检测到循环。
    #[error("[0xP000L003] Cycle detected in workflow: {0}")]
    CycleDetected(String),

    /// [0xP000L004] 任务执行失败。
    #[error("[0xP000L004] Task execution failed: {0}")]
    TaskFailed(String),

    /// [0xP000L005] 工作流超时。
    #[error("[0xP000L005] Workflow timeout")]
    Timeout,

    /// [0xP000L006] 工作流已取消。
    #[error("[0xP000L006] Workflow cancelled")]
    Cancelled,

    /// [0xP000L007] 无效的工作流。
    #[error("[0xP000L007] Invalid workflow: {0}")]
    InvalidWorkflow(String),

    /// [0xP000L008] 序列化错误。
    #[error("[0xP000L008] Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
}

pub type WorkflowResult<T> = std::result::Result<T, WorkflowError>;

impl WorkflowError {
    /// 获取错误代码。
    pub fn error_code(&self) -> &'static str {
        match self {
            WorkflowError::TaskNotFound(_) => "0xP000L001",
            WorkflowError::WorkflowNotFound(_) => "0xP000L002",
            WorkflowError::CycleDetected(_) => "0xP000L003",
            WorkflowError::TaskFailed(_) => "0xP000L004",
            WorkflowError::Timeout => "0xP000L005",
            WorkflowError::Cancelled => "0xP000L006",
            WorkflowError::InvalidWorkflow(_) => "0xP000L007",
            WorkflowError::Serialization(_) => "0xP000L008",
        }
    }
}
