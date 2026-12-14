//! 工作流执行原语。
//!
//! 工作流定义与执行的核心类型。

use crate::error::WorkflowResult;
use crate::executor::TaskContinuation;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// 唯一工作流 ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WorkflowId(pub String);

impl WorkflowId {
    pub fn new() -> Self {
        Self(Uuid::now_v7().to_string())
    }

    pub fn from_string(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for WorkflowId {
    fn default() -> Self {
        Self::new()
    }
}

/// 工作流内唯一的任务 ID。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskId(pub String);

impl TaskId {
    pub fn new() -> Self {
        Self(Uuid::now_v7().to_string())
    }

    pub fn from_string(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Default for TaskId {
    fn default() -> Self {
        Self::new()
    }
}

/// 任务执行状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaskStatus {
    /// 任务等待执行。
    Pending,
    /// 任务已准备运行（依赖满足）。
    Ready,
    /// 任务正在运行。
    Running,
    /// 任务成功完成。
    Completed,
    /// 任务失败。
    Failed(String),
    /// 任务被跳过。
    Skipped,
    /// 任务被取消。
    Cancelled,
}

impl TaskStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed(_) | Self::Skipped | Self::Cancelled
        )
    }

    pub fn is_success(&self) -> bool {
        matches!(self, Self::Completed | Self::Skipped)
    }
}

/// 工作流执行状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkflowStatus {
    /// 工作流已创建但尚未启动。
    Created,
    /// 工作流正在运行。
    Running,
    /// 工作流已暂停。
    Paused,
    /// 工作流已成功完成。
    Completed,
    /// 工作流失败。
    Failed(String),
    /// 工作流已取消。
    Cancelled,
}

impl WorkflowStatus {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed(_) | Self::Cancelled)
    }
}

/// 任务定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskDef {
    /// 任务 ID。
    pub id: TaskId,
    /// 任务名称。
    pub name: String,
    /// 任务描述。
    pub description: Option<String>,
    /// 任务类型（例如“tool”“agent”“script”）。
    pub task_type: String,
    /// 任务输入参数。
    pub input: serde_json::Value,
    /// 任务依赖（必须先于此任务完成）。
    pub dependencies: Vec<TaskId>,
    /// 任务超时时间（秒）。
    pub timeout: Option<u64>,
    /// 最大重试次数。
    pub max_retries: u32,
    /// 重试延迟（秒）。
    pub retry_delay: u64,
    /// 失败时是否继续。
    pub continue_on_failure: bool,
    /// 自定义元数据。
    pub metadata: HashMap<String, String>,
    /// 依赖满足时，值较高者先于值较低者运行。
    #[serde(default)]
    pub priority: i32,
    /// 任务运行期间持有的独占资源声明。
    #[serde(default)]
    pub resources: Vec<String>,
}

impl TaskDef {
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        task_type: impl Into<String>,
    ) -> Self {
        Self {
            id: TaskId::from_string(id),
            name: name.into(),
            description: None,
            task_type: task_type.into(),
            input: serde_json::Value::Null,
            dependencies: Vec::new(),
            timeout: None,
            max_retries: 0,
            retry_delay: 1,
            continue_on_failure: false,
            metadata: HashMap::new(),
            priority: 0,
            resources: Vec::new(),
        }
    }

    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    pub fn with_input(mut self, input: serde_json::Value) -> Self {
        self.input = input;
        self
    }

    pub fn with_dependency(mut self, dep: TaskId) -> Self {
        self.dependencies.push(dep);
        self
    }

    pub fn with_timeout(mut self, timeout: u64) -> Self {
        self.timeout = Some(timeout);
        self
    }

    pub fn with_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    pub fn with_continue_on_failure(mut self, continue_on_failure: bool) -> Self {
        self.continue_on_failure = continue_on_failure;
        self
    }

    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    pub fn with_resources(mut self, resources: impl IntoIterator<Item = String>) -> Self {
        self.resources = resources.into_iter().collect();
        self.resources.sort();
        self.resources.dedup();
        self
    }
}

/// 任务执行结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskResult {
    /// 任务 ID。
    pub task_id: TaskId,
    /// 执行状态。
    pub status: TaskStatus,
    /// 输出数据。
    pub output: serde_json::Value,
    /// 执行时长（秒）。
    pub duration: f64,
    /// 已尝试的重试次数。
    pub retries: u32,
    /// 任务开始时间戳。
    pub started_at: i64,
    /// 任务完成时间戳。
    pub finished_at: i64,
}

impl TaskResult {
    pub fn success(task_id: TaskId, output: serde_json::Value, duration: f64) -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            task_id,
            status: TaskStatus::Completed,
            output,
            duration,
            retries: 0,
            started_at: now - duration as i64,
            finished_at: now,
        }
    }

    pub fn failure(task_id: TaskId, error: impl Into<String>, duration: f64) -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            task_id,
            status: TaskStatus::Failed(error.into()),
            output: serde_json::Value::Null,
            duration,
            retries: 0,
            started_at: now - duration as i64,
            finished_at: now,
        }
    }
}

/// 工作流定义。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowDef {
    /// 工作流 ID。
    pub id: WorkflowId,
    /// 工作流名称。
    pub name: String,
    /// 工作流描述。
    pub description: Option<String>,
    /// 工作流版本。
    pub version: String,
    /// 任务定义。
    pub tasks: HashMap<TaskId, TaskDef>,
    /// 工作流输入参数。
    pub input: serde_json::Value,
    /// 整个工作流的全局超时。
    pub global_timeout: Option<u64>,
    /// 最大并行任务数。
    pub max_parallel: usize,
    /// 自定义元数据。
    pub metadata: HashMap<String, String>,
}

impl WorkflowDef {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: WorkflowId::new(),
            name: name.into(),
            description: None,
            version: "1.0.0".to_string(),
            tasks: HashMap::new(),
            input: serde_json::Value::Null,
            global_timeout: None,
            max_parallel: 16,
            metadata: HashMap::new(),
        }
    }

    pub fn with_description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    pub fn with_task(mut self, task: TaskDef) -> Self {
        self.tasks.insert(task.id.clone(), task);
        self
    }

    pub fn with_input(mut self, input: serde_json::Value) -> Self {
        self.input = input;
        self
    }

    pub fn with_global_timeout(mut self, timeout: u64) -> Self {
        self.global_timeout = Some(timeout);
        self
    }

    pub fn with_max_parallel(mut self, max: usize) -> Self {
        self.max_parallel = max;
        self
    }
}

/// 工作流执行状态。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowState {
    /// 工作流 ID。
    pub workflow_id: WorkflowId,
    /// 执行状态。
    pub status: WorkflowStatus,
    /// 任务状态。
    pub task_states: HashMap<TaskId, TaskStatus>,
    /// 任务结果。
    pub task_results: HashMap<TaskId, TaskResult>,
    /// 工作流输出。
    pub output: serde_json::Value,
    /// 工作流开始时间戳。
    pub started_at: Option<i64>,
    /// 工作流完成时间戳。
    pub finished_at: Option<i64>,
}

/// 防崩溃工作流检查点。
///
/// 仅重放已终结的已完成任务结果。运行中的任务不会序列化为可恢复 future；恢复后会重新调度。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowCheckpoint {
    pub workflow: WorkflowDef,
    pub state: WorkflowState,
    #[serde(default)]
    pub continuations: HashMap<TaskId, TaskContinuation>,
}

impl WorkflowCheckpoint {
    pub fn new(workflow: WorkflowDef, state: WorkflowState) -> WorkflowResult<Self> {
        Self::new_with_continuations(workflow, state, HashMap::new())
    }

    pub fn new_with_continuations(
        workflow: WorkflowDef,
        state: WorkflowState,
        continuations: HashMap<TaskId, TaskContinuation>,
    ) -> WorkflowResult<Self> {
        let checkpoint = Self {
            workflow,
            state,
            continuations,
        };
        checkpoint.validate()?;
        Ok(checkpoint)
    }

    pub fn validate(&self) -> WorkflowResult<()> {
        let workflow = &self.workflow;
        let state = &self.state;
        if workflow.id != state.workflow_id {
            return Err(crate::WorkflowError::InvalidWorkflow(
                "checkpoint workflow ID does not match state".to_string(),
            ));
        }
        if state.task_results.iter().any(|(task_id, result)| {
            !matches!(result.status, TaskStatus::Completed) || !workflow.tasks.contains_key(task_id)
        }) {
            return Err(crate::WorkflowError::InvalidWorkflow(
                "checkpoint may contain only completed tasks from the workflow".to_string(),
            ));
        }
        for (task_id, continuation) in &self.continuations {
            if !workflow.tasks.contains_key(task_id) {
                return Err(crate::WorkflowError::InvalidWorkflow(format!(
                    "checkpoint continuation references unknown task {}",
                    task_id.as_str()
                )));
            }
            if state.task_results.contains_key(task_id) {
                return Err(crate::WorkflowError::InvalidWorkflow(format!(
                    "checkpoint continuation references completed task {}",
                    task_id.as_str()
                )));
            }
            continuation.validate()?;
        }
        Ok(())
    }

    pub fn from_execution(workflow: &WorkflowDef, state: &WorkflowState) -> WorkflowResult<Self> {
        Self::from_execution_with_continuations(workflow, state, &HashMap::new())
    }

    pub fn from_execution_with_continuations(
        workflow: &WorkflowDef,
        state: &WorkflowState,
        continuations: &HashMap<TaskId, TaskContinuation>,
    ) -> WorkflowResult<Self> {
        let mut replay_state = state.clone();
        replay_state
            .task_results
            .retain(|_, result| matches!(result.status, TaskStatus::Completed));
        replay_state.task_states.retain(|task_id, status| {
            matches!(status, TaskStatus::Completed)
                && replay_state.task_results.contains_key(task_id)
        });
        replay_state.status = WorkflowStatus::Paused;
        replay_state.output = serde_json::Value::Null;
        replay_state.finished_at = None;
        Self::new_with_continuations(workflow.clone(), replay_state, continuations.clone())
    }

    pub fn completed_task_ids(&self) -> impl Iterator<Item = TaskId> + '_ {
        self.state
            .task_results
            .iter()
            .filter(|(_, result)| matches!(result.status, TaskStatus::Completed))
            .map(|(task_id, _)| task_id.clone())
    }
}

impl WorkflowState {
    pub fn new(workflow_id: WorkflowId) -> Self {
        Self {
            workflow_id,
            status: WorkflowStatus::Created,
            task_states: HashMap::new(),
            task_results: HashMap::new(),
            output: serde_json::Value::Null,
            started_at: None,
            finished_at: None,
        }
    }

    pub fn start(&mut self) {
        self.status = WorkflowStatus::Running;
        self.started_at = Some(chrono::Utc::now().timestamp());
    }

    pub fn resume(&mut self) {
        self.status = WorkflowStatus::Running;
        if self.started_at.is_none() {
            self.started_at = Some(chrono::Utc::now().timestamp());
        }
        self.finished_at = None;
    }

    pub fn complete(&mut self, output: serde_json::Value) {
        self.status = WorkflowStatus::Completed;
        self.output = output;
        self.finished_at = Some(chrono::Utc::now().timestamp());
    }

    pub fn fail(&mut self, error: impl Into<String>) {
        self.status = WorkflowStatus::Failed(error.into());
        self.finished_at = Some(chrono::Utc::now().timestamp());
    }

    pub fn cancel(&mut self) {
        self.status = WorkflowStatus::Cancelled;
        self.finished_at = Some(chrono::Utc::now().timestamp());
    }

    pub fn is_terminal(&self) -> bool {
        self.status.is_terminal()
    }

    pub fn completed_tasks(&self) -> usize {
        self.task_states.values().filter(|s| s.is_success()).count()
    }

    pub fn failed_tasks(&self) -> usize {
        self.task_states
            .values()
            .filter(|s| matches!(s, TaskStatus::Failed(_)))
            .count()
    }

    pub fn progress(&self) -> f64 {
        if self.task_states.is_empty() {
            return 0.0;
        }
        let completed = self
            .task_states
            .values()
            .filter(|s| s.is_terminal())
            .count();
        completed as f64 / self.task_states.len() as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_task_def() {
        let task = TaskDef::new("task-1", "Test Task", "tool")
            .with_description("A test task")
            .with_timeout(60);

        assert_eq!(task.name, "Test Task");
        assert_eq!(task.timeout, Some(60));
    }

    #[test]
    fn test_workflow_def() {
        let wf = WorkflowDef::new("Test Workflow")
            .with_description("A test workflow")
            .with_max_parallel(8);

        assert_eq!(wf.name, "Test Workflow");
        assert_eq!(wf.max_parallel, 8);
    }

    #[test]
    fn test_workflow_state() {
        let mut state = WorkflowState::new(WorkflowId::new());
        state.start();
        assert!(matches!(state.status, WorkflowStatus::Running));

        state.complete(serde_json::json!({"result": "ok"}));
        assert!(state.is_terminal());
    }

    #[test]
    fn test_task_status() {
        assert!(TaskStatus::Completed.is_terminal());
        assert!(TaskStatus::Completed.is_success());
        assert!(!TaskStatus::Failed("error".to_string()).is_success());
    }
}
