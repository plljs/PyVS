//! 支持并行执行的工作流执行器。

use crate::error::WorkflowResult;
use crate::primitives::*;
use crate::scheduler::DagScheduler;
use async_trait::async_trait;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{RwLock, Semaphore, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

pub const TASK_CONTINUATION_SCHEMA_VERSION: u32 = 1;
pub const MAX_TASK_CONTINUATION_BYTES: usize = 64 * 1024;

/// 任务执行器 trait。
#[async_trait]
pub trait TaskExecutor: Send + Sync {
    /// 执行任务。
    async fn execute(&self, task: &TaskDef, input: serde_json::Value)
    -> WorkflowResult<TaskResult>;

    async fn execute_with_control(
        &self,
        task: &TaskDef,
        input: serde_json::Value,
        _control: TaskExecutionControl,
    ) -> WorkflowResult<TaskExecutionOutcome> {
        self.execute(task, input)
            .await
            .map(TaskExecutionOutcome::Completed)
    }

    fn supports_cooperative_preemption(&self, _task: &TaskDef) -> bool {
        false
    }

    fn cancel(&self) {}
}

pub trait WorkflowCheckpointSink: Send + Sync {
    fn persist(&self, checkpoint: &WorkflowCheckpoint) -> WorkflowResult<()>;
}

#[derive(Debug, Clone, Default)]
pub struct WorkflowCancellationToken {
    cancelled: Arc<AtomicBool>,
}

impl WorkflowCancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

#[derive(Debug, Clone)]
pub struct TaskExecutionControl {
    preemption_requested: Arc<AtomicBool>,
    resume_continuation: Option<TaskContinuation>,
}

impl TaskExecutionControl {
    fn new(resume_continuation: Option<TaskContinuation>) -> Self {
        Self {
            preemption_requested: Arc::new(AtomicBool::new(false)),
            resume_continuation,
        }
    }

    pub fn request_preemption(&self) {
        self.preemption_requested.store(true, Ordering::SeqCst);
    }

    pub fn is_preemption_requested(&self) -> bool {
        self.preemption_requested.load(Ordering::SeqCst)
    }

    pub fn resume_continuation(&self) -> Option<&TaskContinuation> {
        self.resume_continuation.as_ref()
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskContinuation {
    schema_version: u32,
    provenance: String,
    payload: serde_json::Value,
}

impl TaskContinuation {
    pub fn new(provenance: impl Into<String>, payload: serde_json::Value) -> WorkflowResult<Self> {
        let continuation = Self {
            schema_version: TASK_CONTINUATION_SCHEMA_VERSION,
            provenance: provenance.into(),
            payload,
        };
        continuation.validate()?;
        Ok(continuation)
    }

    pub fn provenance(&self) -> &str {
        &self.provenance
    }

    pub fn payload(&self) -> &serde_json::Value {
        &self.payload
    }

    pub fn validate(&self) -> WorkflowResult<()> {
        if self.schema_version != TASK_CONTINUATION_SCHEMA_VERSION {
            return Err(crate::WorkflowError::InvalidWorkflow(format!(
                "unsupported task continuation schema version {}",
                self.schema_version
            )));
        }
        if self.provenance.trim().is_empty() || self.provenance.len() > 256 {
            return Err(crate::WorkflowError::InvalidWorkflow(
                "task continuation provenance must contain 1..=256 bytes".to_string(),
            ));
        }
        if !self.payload.is_object() {
            return Err(crate::WorkflowError::InvalidWorkflow(
                "task continuation payload must be a JSON object".to_string(),
            ));
        }
        reject_sensitive_continuation_fields(&self.payload)?;
        let encoded = serde_json::to_vec(self)?;
        if encoded.len() > MAX_TASK_CONTINUATION_BYTES {
            return Err(crate::WorkflowError::InvalidWorkflow(format!(
                "task continuation exceeds {MAX_TASK_CONTINUATION_BYTES} bytes"
            )));
        }
        Ok(())
    }
}

fn reject_sensitive_continuation_fields(value: &serde_json::Value) -> WorkflowResult<()> {
    match value {
        serde_json::Value::Object(object) => {
            for (key, value) in object {
                let normalized = key
                    .chars()
                    .filter(|character| character.is_ascii_alphanumeric())
                    .flat_map(char::to_lowercase)
                    .collect::<String>();
                if matches!(
                    normalized.as_str(),
                    "password"
                        | "passwd"
                        | "secret"
                        | "token"
                        | "apikey"
                        | "authorization"
                        | "cookie"
                        | "credential"
                        | "credentials"
                ) {
                    return Err(crate::WorkflowError::InvalidWorkflow(format!(
                        "task continuation contains sensitive field `{key}`"
                    )));
                }
                reject_sensitive_continuation_fields(value)?;
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                reject_sensitive_continuation_fields(value)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// 按节点的 `max_retries`、`retry_delay`（秒）和 `timeout`（秒）执行单个任务。
///
/// 每次尝试在设置了 `timeout` 时包裹在 `tokio::time::timeout` 中；超时、执行器返回
/// `Err`、或返回 `TaskStatus::Failed` 都计为一次失败尝试。失败后最多再尝试
/// `max_retries` 次，两次尝试之间等待 `retry_delay` 秒。挂起（`Suspended`）结果不重试，
/// 原样返回。全部尝试失败后返回最后一次失败的结果，并在 `retries` 中记录重试次数。
async fn execute_with_retries(
    exec: &dyn TaskExecutor,
    task: &TaskDef,
    input: serde_json::Value,
    control: TaskExecutionControl,
) -> TaskExecutionOutcome {
    let started = std::time::Instant::now();
    let max_attempts = task.max_retries.saturating_add(1);
    let mut last_error = String::from("task produced no attempts");
    let mut last_failed_result: Option<TaskResult> = None;

    for attempt in 0..max_attempts {
        if attempt > 0 && task.retry_delay > 0 {
            tokio::time::sleep(Duration::from_secs(task.retry_delay)).await;
        }
        let attempt_future = exec.execute_with_control(task, input.clone(), control.clone());
        let attempt_result = match task.timeout {
            Some(secs) => {
                match tokio::time::timeout(Duration::from_secs(secs), attempt_future).await {
                    Ok(result) => result,
                    Err(_) => {
                        last_error = format!("task timed out after {secs}s");
                        last_failed_result = None;
                        continue;
                    }
                }
            }
            None => attempt_future.await,
        };
        match attempt_result {
            Ok(TaskExecutionOutcome::Completed(mut result)) => match &result.status {
                TaskStatus::Failed(error) => {
                    last_error = error.clone();
                    last_failed_result = Some(result);
                }
                _ => {
                    result.retries = attempt;
                    return TaskExecutionOutcome::Completed(result);
                }
            },
            Ok(suspended @ TaskExecutionOutcome::Suspended { .. }) => return suspended,
            Err(error) => {
                last_error = error.to_string();
                last_failed_result = None;
            }
        }
    }

    let mut result = last_failed_result.unwrap_or_else(|| {
        TaskResult::failure(task.id.clone(), last_error, started.elapsed().as_secs_f64())
    });
    result.retries = max_attempts - 1;
    TaskExecutionOutcome::Completed(result)
}

#[derive(Debug, Clone)]
pub enum TaskExecutionOutcome {
    Completed(TaskResult),
    Suspended { continuation: TaskContinuation },
}

struct TaskExecutionEvent {
    task_id: TaskId,
    outcome: TaskExecutionOutcome,
}

/// 基于函数的任务执行器。
pub struct FnTaskExecutor<F>
where
    F: Fn(&TaskDef, serde_json::Value) -> WorkflowResult<TaskResult> + Send + Sync,
{
    pub func: F,
}

#[async_trait]
impl<F> TaskExecutor for FnTaskExecutor<F>
where
    F: Fn(&TaskDef, serde_json::Value) -> WorkflowResult<TaskResult> + Send + Sync,
{
    async fn execute(
        &self,
        task: &TaskDef,
        input: serde_json::Value,
    ) -> WorkflowResult<TaskResult> {
        (self.func)(task, input)
    }
}

/// 工作流执行引擎。
pub struct WorkflowEngine {
    /// 任务执行器。
    executor: Arc<dyn TaskExecutor>,
    /// 最大并行任务数。
    max_parallel: usize,
    cancellation: WorkflowCancellationToken,
    checkpoint_sink: Option<Arc<dyn WorkflowCheckpointSink>>,
}

impl WorkflowEngine {
    /// 创建新的工作流引擎。
    pub fn new<E: TaskExecutor + 'static>(executor: E) -> Self {
        Self {
            executor: Arc::new(executor),
            max_parallel: 16,
            cancellation: WorkflowCancellationToken::new(),
            checkpoint_sink: None,
        }
    }

    /// 从现有的 Arc 执行器创建。
    pub fn from_arc(executor: Arc<dyn TaskExecutor>) -> Self {
        Self {
            executor,
            max_parallel: 16,
            cancellation: WorkflowCancellationToken::new(),
            checkpoint_sink: None,
        }
    }

    /// 设置最大并行任务数。
    pub fn with_max_parallel(mut self, max: usize) -> Self {
        self.max_parallel = max;
        self
    }

    pub fn with_cancellation(mut self, cancellation: WorkflowCancellationToken) -> Self {
        self.cancellation = cancellation;
        self
    }

    pub fn with_checkpoint_sink(
        mut self,
        checkpoint_sink: Arc<dyn WorkflowCheckpointSink>,
    ) -> Self {
        self.checkpoint_sink = Some(checkpoint_sink);
        self
    }

    /// 执行工作流。
    pub async fn execute(&self, workflow: &WorkflowDef) -> WorkflowResult<WorkflowState> {
        self.execute_internal(workflow, None, std::iter::empty(), HashMap::new())
            .await
    }

    pub async fn execute_from_checkpoint(
        &self,
        checkpoint: &WorkflowCheckpoint,
    ) -> WorkflowResult<WorkflowState> {
        checkpoint.validate()?;
        self.execute_internal(
            &checkpoint.workflow,
            Some(checkpoint.state.clone()),
            checkpoint.completed_task_ids(),
            checkpoint.continuations.clone(),
        )
        .await
    }

    async fn execute_internal<I>(
        &self,
        workflow: &WorkflowDef,
        initial_state: Option<WorkflowState>,
        completed: I,
        initial_continuations: HashMap<TaskId, TaskContinuation>,
    ) -> WorkflowResult<WorkflowState>
    where
        I: IntoIterator<Item = TaskId>,
    {
        info!("Starting workflow: {}", workflow.name);

        let mut state = initial_state.unwrap_or_else(|| WorkflowState::new(workflow.id.clone()));
        let mut scheduler = DagScheduler::from_workflow_with_completed(workflow, completed)?;

        if state.status.is_terminal() {
            state.resume();
        } else if state.started_at.is_none() {
            state.start();
        } else {
            state.resume();
        }

        // 使用信号量限制并行度
        let semaphore = Arc::new(Semaphore::new(self.max_parallel.max(1)));
        let state = Arc::new(RwLock::new(state));

        // 任务结果通道
        let (result_tx, mut result_rx) = mpsc::channel::<TaskExecutionEvent>(256);

        // 克隆执行器供生成的任务使用
        let executor = self.executor.clone();
        let mut task_handles: Vec<JoinHandle<()>> = Vec::new();
        let mut running_controls = HashMap::<TaskId, TaskExecutionControl>::new();
        let mut continuations = initial_continuations;
        let mut preemption_requests = HashSet::<TaskId>::new();

        // 执行任务
        while !scheduler.is_finished() {
            if self.cancellation.is_cancelled() {
                executor.cancel();
                for control in running_controls.values() {
                    control.request_preemption();
                }
                for handle in &task_handles {
                    handle.abort();
                }
                let mut state = state.write().await;
                state.cancel();
                if let Some(checkpoint_sink) = &self.checkpoint_sink {
                    checkpoint_sink.persist(
                        &WorkflowCheckpoint::from_execution_with_continuations(
                            workflow,
                            &state,
                            &continuations,
                        )?,
                    )?;
                }
                return Ok(state.clone());
            }
            // 获取就绪任务
            while let Ok(permit) = semaphore.clone().try_acquire_owned() {
                let Some(task_id) = scheduler.next_ready() else {
                    drop(permit);
                    break;
                };
                let task = scheduler.get_task(&task_id).cloned().ok_or_else(|| {
                    crate::WorkflowError::InvalidWorkflow(format!(
                        "scheduler returned unknown task {}",
                        task_id.as_str()
                    ))
                })?;
                let input = workflow.input.clone();
                let tx = result_tx.clone();
                let exec = executor.clone();
                let control = TaskExecutionControl::new(continuations.get(&task_id).cloned());

                scheduler.start_task(&task_id);
                running_controls.insert(task_id.clone(), control.clone());

                task_handles.push(tokio::spawn(async move {
                    let outcome = execute_with_retries(exec.as_ref(), &task, input, control).await;
                    let _ = tx.send(TaskExecutionEvent { task_id, outcome }).await;
                    drop(permit);
                }));
            }

            if let Some(task_id) = scheduler.preemption_candidate_for_ready()
                && !preemption_requests.contains(&task_id)
                && let Some(task) = scheduler.get_task(&task_id)
                && executor.supports_cooperative_preemption(task)
                && let Some(control) = running_controls.get(&task_id)
            {
                control.request_preemption();
                preemption_requests.insert(task_id);
            }

            // 等待任意任务完成
            if let Ok(Some(event)) =
                tokio::time::timeout(Duration::from_millis(25), result_rx.recv()).await
            {
                running_controls.remove(&event.task_id);
                preemption_requests.remove(&event.task_id);
                match event.outcome {
                    TaskExecutionOutcome::Completed(result) => {
                        if result.task_id != event.task_id {
                            return Err(crate::WorkflowError::InvalidWorkflow(format!(
                                "task executor returned mismatched task ID {} for {}",
                                result.task_id.as_str(),
                                event.task_id.as_str()
                            )));
                        }
                        continuations.remove(&event.task_id);
                        let checkpoint = {
                            let mut state = state.write().await;
                            state
                                .task_states
                                .insert(result.task_id.clone(), result.status.clone());
                            state
                                .task_results
                                .insert(result.task_id.clone(), result.clone());

                            match &result.status {
                                TaskStatus::Completed => {
                                    scheduler.complete_task(&result.task_id);
                                    debug!("Task completed: {}", result.task_id.as_str());
                                }
                                TaskStatus::Failed(_) => {
                                    scheduler.fail_task(&result.task_id);
                                    warn!("Task failed: {}", result.task_id.as_str());
                                }
                                _ => {}
                            }
                            self.checkpoint_sink
                                .as_ref()
                                .map(|_| {
                                    WorkflowCheckpoint::from_execution_with_continuations(
                                        workflow,
                                        &state,
                                        &continuations,
                                    )
                                })
                                .transpose()?
                        };
                        if let (Some(checkpoint_sink), Some(checkpoint)) =
                            (&self.checkpoint_sink, checkpoint)
                        {
                            checkpoint_sink.persist(&checkpoint)?;
                        }
                    }
                    TaskExecutionOutcome::Suspended { continuation } => {
                        continuation.validate()?;
                        scheduler.suspend_task(&event.task_id)?;
                        continuations.insert(event.task_id.clone(), continuation);
                        scheduler.resume_task(&event.task_id)?;
                        let checkpoint = {
                            let mut state = state.write().await;
                            state.task_states.insert(event.task_id, TaskStatus::Ready);
                            self.checkpoint_sink
                                .as_ref()
                                .map(|_| {
                                    WorkflowCheckpoint::from_execution_with_continuations(
                                        workflow,
                                        &state,
                                        &continuations,
                                    )
                                })
                                .transpose()?
                        };
                        if let (Some(checkpoint_sink), Some(checkpoint)) =
                            (&self.checkpoint_sink, checkpoint)
                        {
                            checkpoint_sink.persist(&checkpoint)?;
                        }
                    }
                }
            } else if result_tx.is_closed() && !scheduler.is_finished() {
                return Err(crate::WorkflowError::InvalidWorkflow(
                    "workflow stalled without runnable or running tasks".to_string(),
                ));
            }
        }

        // 完成工作流
        let mut state = state.read().await.clone();
        let failed_count = state.failed_tasks();

        if failed_count > 0 {
            state.fail(format!("{} tasks failed", failed_count));
        } else {
            // 收集所有任务的输出
            let outputs: HashMap<String, serde_json::Value> = state
                .task_results
                .values()
                .filter_map(|r| {
                    if matches!(r.status, TaskStatus::Completed) {
                        Some((r.task_id.as_str().to_string(), r.output.clone()))
                    } else {
                        None
                    }
                })
                .collect();

            let output = serde_json::to_value(outputs).unwrap_or(serde_json::Value::Null);
            state.complete(output);
        }

        info!(
            "Workflow completed: {} (status: {:?})",
            workflow.name, state.status
        );
        Ok(state)
    }
}

/// 返回模拟结果的简单任务执行器。
#[cfg(test)]
pub struct MockTaskExecutor;

#[cfg(test)]
#[async_trait]
impl TaskExecutor for MockTaskExecutor {
    async fn execute(
        &self,
        task: &TaskDef,
        _input: serde_json::Value,
    ) -> WorkflowResult<TaskResult> {
        debug!("Executing task: {}", task.name);
        tokio::time::sleep(Duration::from_millis(100)).await;

        Ok(TaskResult::success(
            task.id.clone(),
            serde_json::json!({"result": format!("{} completed", task.name)}),
            0.1,
        ))
    }
}

struct UnconfiguredTaskExecutor;

#[async_trait]
impl TaskExecutor for UnconfiguredTaskExecutor {
    async fn execute(
        &self,
        task: &TaskDef,
        _input: serde_json::Value,
    ) -> WorkflowResult<TaskResult> {
        Err(crate::WorkflowError::TaskFailed(format!(
            "workflow executor is not configured for task {}",
            task.id.as_str()
        )))
    }
}

/// 用于创建工作流引擎的构建器。
pub struct WorkflowEngineBuilder {
    executor: Option<Arc<dyn TaskExecutor>>,
    max_parallel: usize,
    cancellation: WorkflowCancellationToken,
    checkpoint_sink: Option<Arc<dyn WorkflowCheckpointSink>>,
}

impl WorkflowEngineBuilder {
    pub fn new() -> Self {
        Self {
            executor: None,
            max_parallel: 16,
            cancellation: WorkflowCancellationToken::new(),
            checkpoint_sink: None,
        }
    }

    pub fn executor<E: TaskExecutor + 'static>(mut self, executor: E) -> Self {
        self.executor = Some(Arc::new(executor));
        self
    }

    pub fn executor_arc(mut self, executor: Arc<dyn TaskExecutor>) -> Self {
        self.executor = Some(executor);
        self
    }

    pub fn max_parallel(mut self, max: usize) -> Self {
        self.max_parallel = max;
        self
    }

    pub fn cancellation(mut self, cancellation: WorkflowCancellationToken) -> Self {
        self.cancellation = cancellation;
        self
    }

    pub fn checkpoint_sink(mut self, checkpoint_sink: Arc<dyn WorkflowCheckpointSink>) -> Self {
        self.checkpoint_sink = Some(checkpoint_sink);
        self
    }

    pub fn build(self) -> WorkflowEngine {
        let executor = self
            .executor
            .unwrap_or_else(|| Arc::new(UnconfiguredTaskExecutor));
        let mut engine = WorkflowEngine::from_arc(executor)
            .with_max_parallel(self.max_parallel)
            .with_cancellation(self.cancellation);
        if let Some(checkpoint_sink) = self.checkpoint_sink {
            engine = engine.with_checkpoint_sink(checkpoint_sink);
        }
        engine
    }
}

impl Default for WorkflowEngineBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    struct RecordingTaskExecutor {
        executed: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl TaskExecutor for RecordingTaskExecutor {
        async fn execute(
            &self,
            task: &TaskDef,
            _input: serde_json::Value,
        ) -> WorkflowResult<TaskResult> {
            self.executed
                .lock()
                .unwrap()
                .push(task.id.as_str().to_string());
            Ok(TaskResult::success(
                task.id.clone(),
                serde_json::json!({"ok": true}),
                0.0,
            ))
        }
    }

    struct CancellableExecutor {
        cancelled: Arc<AtomicUsize>,
    }

    struct PreemptibleExecutor {
        events: Arc<Mutex<Vec<String>>>,
    }

    struct NonPreemptibleExecutor {
        events: Arc<Mutex<Vec<String>>>,
    }

    struct RecordingCheckpointSink {
        checkpoints: Arc<Mutex<Vec<WorkflowCheckpoint>>>,
    }

    impl WorkflowCheckpointSink for RecordingCheckpointSink {
        fn persist(&self, checkpoint: &WorkflowCheckpoint) -> WorkflowResult<()> {
            self.checkpoints.lock().unwrap().push(checkpoint.clone());
            Ok(())
        }
    }

    #[async_trait]
    impl TaskExecutor for NonPreemptibleExecutor {
        async fn execute(
            &self,
            task: &TaskDef,
            _input: serde_json::Value,
        ) -> WorkflowResult<TaskResult> {
            if task.id.as_str() == "low" {
                tokio::time::sleep(Duration::from_millis(45)).await;
            } else if task.id.as_str() == "gate" {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            self.events
                .lock()
                .unwrap()
                .push(format!("{}:completed", task.id.as_str()));
            Ok(TaskResult::success(
                task.id.clone(),
                serde_json::Value::Null,
                0.0,
            ))
        }
    }

    #[async_trait]
    impl TaskExecutor for PreemptibleExecutor {
        async fn execute(
            &self,
            task: &TaskDef,
            _input: serde_json::Value,
        ) -> WorkflowResult<TaskResult> {
            self.events
                .lock()
                .unwrap()
                .push(format!("{}:completed", task.id.as_str()));
            Ok(TaskResult::success(
                task.id.clone(),
                serde_json::json!({"task": task.id.as_str()}),
                0.0,
            ))
        }

        async fn execute_with_control(
            &self,
            task: &TaskDef,
            input: serde_json::Value,
            control: TaskExecutionControl,
        ) -> WorkflowResult<TaskExecutionOutcome> {
            if task.id.as_str() != "low" {
                if task.id.as_str() == "gate" {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                return self
                    .execute(task, input)
                    .await
                    .map(TaskExecutionOutcome::Completed);
            }
            if control.resume_continuation().is_some() {
                self.events.lock().unwrap().push("low:resumed".to_string());
                return self
                    .execute(task, input)
                    .await
                    .map(TaskExecutionOutcome::Completed);
            }
            loop {
                if control.is_preemption_requested() {
                    self.events
                        .lock()
                        .unwrap()
                        .push("low:suspended".to_string());
                    return Ok(TaskExecutionOutcome::Suspended {
                        continuation: TaskContinuation::new(
                            "test.preemptible.low",
                            serde_json::json!({"phase": "safe-point"}),
                        )?,
                    });
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }

        fn supports_cooperative_preemption(&self, task: &TaskDef) -> bool {
            task.id.as_str() == "low"
        }
    }

    #[async_trait]
    impl TaskExecutor for CancellableExecutor {
        async fn execute(
            &self,
            task: &TaskDef,
            _input: serde_json::Value,
        ) -> WorkflowResult<TaskResult> {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Ok(TaskResult::success(
                task.id.clone(),
                serde_json::Value::Null,
                5.0,
            ))
        }

        fn cancel(&self) {
            self.cancelled.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn test_workflow_engine() {
        let engine = WorkflowEngine::new(MockTaskExecutor);

        let mut workflow = WorkflowDef::new("Test Workflow").with_max_parallel(4);

        let task1 = TaskDef::new("t1", "Task 1", "mock");
        let task2 = TaskDef::new("t2", "Task 2", "mock").with_dependency(TaskId::from_string("t1"));

        workflow = workflow.with_task(task1).with_task(task2);

        let state = engine.execute(&workflow).await.unwrap();
        assert!(matches!(state.status, WorkflowStatus::Completed));
    }

    #[tokio::test]
    async fn test_parallel_execution() {
        let engine = WorkflowEngine::new(MockTaskExecutor).with_max_parallel(4);

        let mut workflow = WorkflowDef::new("Parallel Workflow");

        // 创建 4 个相互独立的任务
        for i in 0..4 {
            let task = TaskDef::new(format!("t{}", i), format!("Task {}", i), "mock");
            workflow = workflow.with_task(task);
        }

        let start = std::time::Instant::now();
        let state = engine.execute(&workflow).await.unwrap();
        let duration = start.elapsed();

        // 并行时应在约 100 毫秒内完成，串行时约 400 毫秒
        assert!(duration < Duration::from_millis(300));
        assert!(matches!(state.status, WorkflowStatus::Completed));
    }

    #[tokio::test]
    async fn builder_without_executor_fails_closed() {
        let engine = WorkflowEngineBuilder::new().build();
        let workflow =
            WorkflowDef::new("unconfigured").with_task(TaskDef::new("task", "task", "real"));

        let state = engine.execute(&workflow).await.unwrap();

        assert!(matches!(state.status, WorkflowStatus::Failed(_)));
        let result = state
            .task_results
            .get(&TaskId::from_string("task"))
            .unwrap();
        assert!(matches!(
            &result.status,
            TaskStatus::Failed(error)
                if error.contains("workflow executor is not configured")
        ));
    }

    #[tokio::test]
    async fn cancellation_aborts_running_tasks_and_calls_executor_hook() {
        let cancelled = Arc::new(AtomicUsize::new(0));
        let cancellation = WorkflowCancellationToken::new();
        let engine = WorkflowEngine::new(CancellableExecutor {
            cancelled: cancelled.clone(),
        })
        .with_cancellation(cancellation.clone());
        let workflow = WorkflowDef::new("cancel").with_task(TaskDef::new("slow", "slow", "mock"));
        let cancel_task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            cancellation.cancel();
        });
        let state = engine.execute(&workflow).await.unwrap();
        cancel_task.await.unwrap();
        assert_eq!(state.status, WorkflowStatus::Cancelled);
        assert_eq!(cancelled.load(Ordering::SeqCst), 1);
        assert!(state.task_results.is_empty());
    }

    #[tokio::test]
    async fn checkpoint_resume_replays_only_unfinished_tasks() {
        let mut workflow = WorkflowDef::new("checkpoint");
        let first = TaskDef::new("first", "first", "mock");
        let second =
            TaskDef::new("second", "second", "mock").with_dependency(TaskId::from_string("first"));
        workflow = workflow.with_task(first).with_task(second);

        let mut state = WorkflowState::new(workflow.id.clone());
        let first_id = TaskId::from_string("first");
        let first_result =
            TaskResult::success(first_id.clone(), serde_json::json!({"first": true}), 0.0);
        state
            .task_states
            .insert(first_id.clone(), TaskStatus::Completed);
        state.task_results.insert(first_id, first_result);
        let checkpoint = WorkflowCheckpoint::new(workflow.clone(), state).unwrap();
        let executed = Arc::new(Mutex::new(Vec::new()));
        let engine = WorkflowEngine::new(RecordingTaskExecutor {
            executed: executed.clone(),
        });

        let resumed = engine.execute_from_checkpoint(&checkpoint).await.unwrap();
        assert_eq!(resumed.status, WorkflowStatus::Completed);
        assert_eq!(executed.lock().unwrap().as_slice(), ["second"]);
        assert_eq!(resumed.task_results.len(), 2);

        let encoded = serde_json::to_vec(&checkpoint).unwrap();
        let decoded: WorkflowCheckpoint = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(
            decoded.completed_task_ids().collect::<Vec<_>>(),
            vec![TaskId::from_string("first")]
        );
    }

    #[tokio::test]
    async fn cooperative_preemption_releases_resource_then_resumes_from_continuation() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let checkpoints = Arc::new(Mutex::new(Vec::new()));
        let mut workflow = WorkflowDef::new("preempt").with_max_parallel(2);
        let gate = TaskDef::new("gate", "gate", "mock").with_priority(5);
        let low = TaskDef::new("low", "low", "mock")
            .with_priority(1)
            .with_resources(["workspace".to_string()]);
        let high = TaskDef::new("high", "high", "mock")
            .with_priority(10)
            .with_resources(["workspace".to_string()])
            .with_dependency(TaskId::from_string("gate"));
        workflow = workflow.with_task(gate).with_task(low).with_task(high);
        let state = WorkflowEngine::new(PreemptibleExecutor {
            events: events.clone(),
        })
        .with_max_parallel(2)
        .with_checkpoint_sink(Arc::new(RecordingCheckpointSink {
            checkpoints: checkpoints.clone(),
        }))
        .execute(&workflow)
        .await
        .unwrap();
        assert_eq!(state.status, WorkflowStatus::Completed);
        assert!(checkpoints.lock().unwrap().iter().any(|checkpoint| {
            checkpoint
                .continuations
                .contains_key(&TaskId::from_string("low"))
        }));
        let events = events.lock().unwrap().clone();
        let suspended = events
            .iter()
            .position(|event| event == "low:suspended")
            .unwrap();
        let high = events
            .iter()
            .position(|event| event == "high:completed")
            .unwrap();
        let resumed = events
            .iter()
            .position(|event| event == "low:resumed")
            .unwrap();
        assert!(suspended < high && high < resumed, "events={events:?}");
    }

    #[tokio::test]
    async fn non_preemptible_executor_is_never_aborted_or_suspended() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let mut workflow = WorkflowDef::new("no-preempt").with_max_parallel(2);
        let gate = TaskDef::new("gate", "gate", "mock").with_priority(5);
        let low = TaskDef::new("low", "low", "mock")
            .with_priority(1)
            .with_resources(["workspace".to_string()]);
        let high = TaskDef::new("high", "high", "mock")
            .with_priority(10)
            .with_resources(["workspace".to_string()])
            .with_dependency(TaskId::from_string("gate"));
        workflow = workflow.with_task(gate).with_task(low).with_task(high);
        let state = WorkflowEngine::new(NonPreemptibleExecutor {
            events: events.clone(),
        })
        .with_max_parallel(2)
        .execute(&workflow)
        .await
        .unwrap();
        assert_eq!(state.status, WorkflowStatus::Completed);
        assert_eq!(
            events.lock().unwrap().as_slice(),
            ["gate:completed", "low:completed", "high:completed"]
        );
    }

    /// 前 `fail_times` 次调用返回失败（`Err` 或 `Failed` 结果），之后成功；
    /// 每次调用先休眠 `delay`，用于模拟超时。
    struct FlakyNode {
        calls: Arc<AtomicUsize>,
        fail_times: usize,
        delay: Duration,
        fail_with_err: bool,
    }

    #[async_trait]
    impl TaskExecutor for FlakyNode {
        async fn execute(
            &self,
            task: &TaskDef,
            _input: serde_json::Value,
        ) -> WorkflowResult<TaskResult> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            if !self.delay.is_zero() {
                tokio::time::sleep(self.delay).await;
            }
            if call < self.fail_times {
                if self.fail_with_err {
                    return Err(crate::WorkflowError::TaskFailed(format!("boom {call}")));
                }
                return Ok(TaskResult::failure(
                    task.id.clone(),
                    format!("boom {call}"),
                    0.0,
                ));
            }
            Ok(TaskResult::success(
                task.id.clone(),
                serde_json::json!({"call": call}),
                0.0,
            ))
        }
    }

    fn flaky_workflow(task: TaskDef) -> WorkflowDef {
        WorkflowDef::new("retry").with_task(task)
    }

    #[tokio::test]
    async fn retries_until_success_and_records_retry_count() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = WorkflowEngine::new(FlakyNode {
            calls: calls.clone(),
            fail_times: 2,
            delay: Duration::ZERO,
            fail_with_err: false,
        });
        let task = TaskDef::new("n", "n", "mock").with_retries(3);
        let state = engine.execute(&flaky_workflow(task)).await.unwrap();
        assert_eq!(state.status, WorkflowStatus::Completed);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let result = state.task_results.get(&TaskId::from_string("n")).unwrap();
        assert_eq!(result.status, TaskStatus::Completed);
        assert_eq!(result.retries, 2);
    }

    #[tokio::test]
    async fn retries_exhausted_reports_failure_after_max_attempts() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = WorkflowEngine::new(FlakyNode {
            calls: calls.clone(),
            fail_times: usize::MAX,
            delay: Duration::ZERO,
            fail_with_err: true,
        });
        let task = TaskDef::new("n", "n", "mock").with_retries(2);
        let state = engine.execute(&flaky_workflow(task)).await.unwrap();
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));
        // 1 initial attempt + 2 retries.
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let result = state.task_results.get(&TaskId::from_string("n")).unwrap();
        assert!(matches!(&result.status, TaskStatus::Failed(e) if e.contains("boom")));
        assert_eq!(result.retries, 2);
    }

    #[tokio::test]
    async fn no_retries_by_default_executes_once() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = WorkflowEngine::new(FlakyNode {
            calls: calls.clone(),
            fail_times: 1,
            delay: Duration::ZERO,
            fail_with_err: false,
        });
        let task = TaskDef::new("n", "n", "mock");
        let state = engine.execute(&flaky_workflow(task)).await.unwrap();
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn retry_delay_is_applied_between_attempts() {
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = WorkflowEngine::new(FlakyNode {
            calls: calls.clone(),
            fail_times: 1,
            delay: Duration::ZERO,
            fail_with_err: false,
        });
        let mut task = TaskDef::new("n", "n", "mock").with_retries(1);
        task.retry_delay = 1;
        let start = std::time::Instant::now();
        let state = engine.execute(&flaky_workflow(task)).await.unwrap();
        assert_eq!(state.status, WorkflowStatus::Completed);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(start.elapsed() >= Duration::from_secs(1));
    }

    #[tokio::test]
    async fn timeout_counts_as_failed_attempt_and_is_retried() {
        let calls = Arc::new(AtomicUsize::new(0));
        // First attempt sleeps past the 1s timeout; the second returns immediately.
        let engine = WorkflowEngine::new(FlakyNode {
            calls: calls.clone(),
            fail_times: 0,
            delay: Duration::from_secs(3),
            fail_with_err: false,
        });
        let mut task = TaskDef::new("n", "n", "mock")
            .with_timeout(1)
            .with_retries(1);
        task.retry_delay = 0;
        let start = std::time::Instant::now();
        let state = engine.execute(&flaky_workflow(task)).await.unwrap();
        // Both attempts sleep 3s but are cut off at 1s each; the final result is a timeout failure.
        assert!(matches!(state.status, WorkflowStatus::Failed(_)));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(start.elapsed() < Duration::from_millis(2500));
        let result = state.task_results.get(&TaskId::from_string("n")).unwrap();
        assert!(matches!(&result.status, TaskStatus::Failed(e) if e.contains("timed out")));
    }

    #[tokio::test]
    async fn timeout_then_success_completes_with_retry() {
        struct SlowOnce {
            calls: Arc<AtomicUsize>,
        }
        #[async_trait]
        impl TaskExecutor for SlowOnce {
            async fn execute(
                &self,
                task: &TaskDef,
                _input: serde_json::Value,
            ) -> WorkflowResult<TaskResult> {
                if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
                Ok(TaskResult::success(
                    task.id.clone(),
                    serde_json::Value::Null,
                    0.0,
                ))
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let engine = WorkflowEngine::new(SlowOnce {
            calls: calls.clone(),
        });
        let task = TaskDef::new("n", "n", "mock")
            .with_timeout(1)
            .with_retries(1);
        let state = engine.execute(&flaky_workflow(task)).await.unwrap();
        assert_eq!(state.status, WorkflowStatus::Completed);
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let result = state.task_results.get(&TaskId::from_string("n")).unwrap();
        assert_eq!(result.retries, 1);
    }

    #[test]
    fn continuation_rejects_sensitive_nested_fields() {
        let error = TaskContinuation::new(
            "test",
            serde_json::json!({"resume": {"api_key": "do-not-store"}}),
        )
        .unwrap_err();
        assert!(error.to_string().contains("sensitive field"));
    }

    #[test]
    fn continuation_rejects_non_object_oversize_and_unknown_version() {
        assert!(TaskContinuation::new("test", serde_json::json!([1, 2, 3])).is_err());
        let oversized = "x".repeat(MAX_TASK_CONTINUATION_BYTES);
        assert!(TaskContinuation::new("test", serde_json::json!({"state": oversized})).is_err());
        let invalid: TaskContinuation = serde_json::from_value(serde_json::json!({
            "schema_version": 99,
            "provenance": "test",
            "payload": {"state": "ok"}
        }))
        .unwrap();
        assert!(invalid.validate().is_err());
    }

    #[tokio::test]
    async fn durable_continuation_roundtrip_resumes_at_executor_safe_point() {
        let workflow =
            WorkflowDef::new("durable-continuation").with_task(TaskDef::new("low", "low", "mock"));
        let state = WorkflowState::new(workflow.id.clone());
        let continuation = TaskContinuation::new(
            "test.durable.low",
            serde_json::json!({"phase": "safe-point"}),
        )
        .unwrap();
        let checkpoint = WorkflowCheckpoint::from_execution_with_continuations(
            &workflow,
            &state,
            &HashMap::from([(TaskId::from_string("low"), continuation)]),
        )
        .unwrap();
        let encoded = serde_json::to_vec(&checkpoint).unwrap();
        let decoded: WorkflowCheckpoint = serde_json::from_slice(&encoded).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let resumed = WorkflowEngine::new(PreemptibleExecutor {
            events: events.clone(),
        })
        .execute_from_checkpoint(&decoded)
        .await
        .unwrap();
        assert_eq!(resumed.status, WorkflowStatus::Completed);
        assert_eq!(
            events.lock().unwrap().as_slice(),
            ["low:resumed", "low:completed"]
        );
    }

    #[tokio::test]
    async fn tampered_durable_continuation_fails_closed_before_dispatch() {
        let workflow =
            WorkflowDef::new("tampered-continuation").with_task(TaskDef::new("low", "low", "mock"));
        let checkpoint = WorkflowCheckpoint::from_execution_with_continuations(
            &workflow,
            &WorkflowState::new(workflow.id.clone()),
            &HashMap::from([(
                TaskId::from_string("low"),
                TaskContinuation::new(
                    "test.durable.low",
                    serde_json::json!({"phase": "safe-point"}),
                )
                .unwrap(),
            )]),
        )
        .unwrap();
        let mut encoded = serde_json::to_value(checkpoint).unwrap();
        encoded["continuations"]["low"]["schema_version"] = serde_json::json!(99);
        let tampered: WorkflowCheckpoint = serde_json::from_value(encoded).unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let error = WorkflowEngine::new(PreemptibleExecutor {
            events: events.clone(),
        })
        .execute_from_checkpoint(&tampered)
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unsupported task continuation schema")
        );
        assert!(events.lock().unwrap().is_empty());
    }
}
