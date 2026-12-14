//! PoemAI 工作流编排引擎。
//!
//! 本 crate 提供功能强大的工作流编排引擎，支持：
//! - 基于 DAG 的任务调度
//! - 并行执行
//! - 依赖解析
//! - 错误处理与重试逻辑

pub mod error;
pub mod executor;
pub mod plan_ir;
pub mod primitives;
pub mod scheduler;

pub use error::{WorkflowError, WorkflowResult};
#[cfg(test)]
pub use executor::MockTaskExecutor;
pub use executor::{
    MAX_TASK_CONTINUATION_BYTES, TASK_CONTINUATION_SCHEMA_VERSION, TaskContinuation,
    TaskExecutionControl, TaskExecutionOutcome, TaskExecutor, WorkflowCancellationToken,
    WorkflowCheckpointSink, WorkflowEngine, WorkflowEngineBuilder,
};
pub use plan_ir::{PlanIr, PlanNode, PlanNodeKind, TypedPlanEngine, TypedPlanExecutor};
pub use primitives::{
    TaskDef, TaskId, TaskResult, TaskStatus, WorkflowCheckpoint, WorkflowDef, WorkflowId,
    WorkflowState, WorkflowStatus,
};
pub use scheduler::{DagScheduler, SchedulerStats};
