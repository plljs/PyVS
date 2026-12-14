//! 并行工具执行引擎。
//!
//! 实现read-only工具批量并发执行和subagent并发spawn。
//! 基于依赖分析构建执行DAG，最大化并行度。
//!
//! **使用现状：** `execute_scoped_preserving_order` 由 `real_loop` 使用；
//! `ParallelExecutor` / `ParallelExecutorConfig` / `ExecutionMode` 等结构目前
//! 没有生产调用者（仅本文件测试），保留待接入或删除。

use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

/// A scoped worker failed before producing its result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("scoped worker for input {index} failed: {reason}")]
pub struct ScopedExecutionError {
    pub index: usize,
    pub reason: String,
}

fn run_scoped_work<R>(index: usize, work: impl FnOnce() -> R) -> Result<R, ScopedExecutionError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).map_err(|payload| {
        let reason = payload
            .downcast_ref::<&str>()
            .map(|message| (*message).to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "worker panicked with a non-string payload".to_string());
        ScopedExecutionError { index, reason }
    })
}

/// Run borrowed work concurrently without detaching it from the caller's execution scope.
///
/// The returned values always follow the input order. At most `max_concurrent` workers are
/// created, and every worker is joined before this function returns. This makes the helper
/// suitable for session-scoped registries and cancellation controls that cannot be moved into a
/// `'static` Tokio task.
pub fn execute_scoped_preserving_order<T, R, F>(
    items: &[T],
    max_concurrent: usize,
    execute: F,
) -> Vec<Result<R, ScopedExecutionError>>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    if items.len() == 1 || max_concurrent <= 1 {
        return items
            .iter()
            .enumerate()
            .map(|(index, item)| run_scoped_work(index, || execute(item)))
            .collect();
    }

    let worker_count = max_concurrent.max(1).min(items.len());
    let next_index = std::sync::atomic::AtomicUsize::new(0);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let sender = sender.clone();
            let execute = &execute;
            let next_index = &next_index;
            scope.spawn(move || {
                loop {
                    let index = next_index.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    let result = run_scoped_work(index, || execute(item));
                    if sender.send((index, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
    });

    let mut ordered = std::iter::repeat_with(|| None)
        .take(items.len())
        .collect::<Vec<Option<Result<R, ScopedExecutionError>>>>();
    for (index, result) in receiver {
        ordered[index] = Some(result);
    }
    ordered
        .into_iter()
        .enumerate()
        .map(|(index, result)| {
            result.unwrap_or_else(|| {
                Err(ScopedExecutionError {
                    index,
                    reason: "worker exited without producing a result".to_string(),
                })
            })
        })
        .collect()
}

/// Run owned work concurrently while preserving input order and structured thread lifetime.
pub fn execute_scoped_owned_preserving_order<T, R, F>(
    items: Vec<T>,
    max_concurrent: usize,
    execute: F,
) -> Vec<Result<R, ScopedExecutionError>>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    if items.is_empty() {
        return Vec::new();
    }
    if items.len() == 1 || max_concurrent <= 1 {
        return items
            .into_iter()
            .enumerate()
            .map(|(index, item)| run_scoped_work(index, || execute(item)))
            .collect();
    }

    let item_count = items.len();
    let worker_count = max_concurrent.max(1).min(item_count);
    let items = items
        .into_iter()
        .map(|item| Mutex::new(Some(item)))
        .collect::<Vec<_>>();
    let next_index = std::sync::atomic::AtomicUsize::new(0);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let sender = sender.clone();
            let execute = &execute;
            let next_index = &next_index;
            let items = &items;
            scope.spawn(move || {
                loop {
                    let index = next_index.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(item) = items.get(index) else {
                        break;
                    };
                    let item = item
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .take();
                    let result = match item {
                        Some(item) => run_scoped_work(index, || execute(item)),
                        None => Err(ScopedExecutionError {
                            index,
                            reason: "work item was taken more than once".to_string(),
                        }),
                    };
                    if sender.send((index, result)).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
    });

    let mut ordered = std::iter::repeat_with(|| None)
        .take(item_count)
        .collect::<Vec<Option<Result<R, ScopedExecutionError>>>>();
    for (index, result) in receiver {
        ordered[index] = Some(result);
    }
    ordered
        .into_iter()
        .enumerate()
        .map(|(index, result)| {
            result.unwrap_or_else(|| {
                Err(ScopedExecutionError {
                    index,
                    reason: "worker exited without producing a result".to_string(),
                })
            })
        })
        .collect()
}

/// 可并行化的read-only工具列表
pub const PARALLELIZABLE_TOOLS: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "TaskList",
    "search_tools",
    "find_symbol",
    "find_referencing_symbols",
    "LspGotoDefinition",
    "LspFindReferences",
    "LspHover",
];

/// 工具调用请求
#[derive(Debug, Clone)]
pub struct ToolCallRequest {
    /// 工具调用ID
    pub call_id: String,
    /// 工具名称
    pub tool_name: String,
    /// 工具参数
    pub arguments: Value,
    /// 是否可以并行执行
    pub parallelizable: bool,
    /// 文件路径依赖（用于依赖分析）
    pub file_dependencies: Vec<String>,
}

/// 工具执行结果
#[derive(Debug, Clone)]
pub struct ToolExecutionResult {
    /// 工具调用ID
    pub call_id: String,
    /// 工具名称
    pub tool_name: String,
    /// 执行是否成功
    pub success: bool,
    /// 结果内容
    pub result: Value,
    /// 错误信息（如果失败）
    pub error: Option<String>,
    /// 执行时间（毫秒）
    pub duration_ms: u64,
    /// 执行模式（并行/顺序）
    pub execution_mode: ExecutionMode,
}

/// 执行模式
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// 并行执行
    Parallel,
    /// 批量执行（一组工具并行）
    Batched,
    /// 顺序执行
    Sequential,
}

/// 工具执行器 trait
pub trait ToolExecutor: Send + Sync {
    /// 执行单个工具调用
    fn execute_tool(
        &self,
        tool_name: &str,
        arguments: &Value,
    ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send>>;
}

/// 并行执行引擎配置
#[derive(Debug, Clone)]
pub struct ParallelExecutorConfig {
    /// 最大并发数
    pub max_concurrent: usize,
    /// 执行超时（秒）
    pub timeout_secs: u64,
    /// 是否启用批量执行
    pub enable_batching: bool,
    /// 批量执行最小数量
    pub batch_min_size: usize,
}

impl Default for ParallelExecutorConfig {
    fn default() -> Self {
        Self {
            max_concurrent: 10,
            timeout_secs: 120,
            enable_batching: true,
            batch_min_size: 2,
        }
    }
}

/// 并行工具执行引擎
pub struct ParallelExecutor {
    config: ParallelExecutorConfig,
    /// 工具执行器
    executor: Arc<dyn ToolExecutor>,
    /// 执行统计
    stats: Mutex<HashMap<String, ExecutionStats>>,
}

/// 执行统计
#[derive(Debug, Clone, Default)]
pub struct ExecutionStats {
    pub total_calls: u64,
    pub parallel_calls: u64,
    pub sequential_calls: u64,
    pub total_time_ms: u64,
    pub average_time_ms: u64,
    pub success_rate: f32,
}

impl ParallelExecutor {
    /// 创建新的并行执行引擎
    pub fn new(config: ParallelExecutorConfig, executor: Arc<dyn ToolExecutor>) -> Self {
        let config = ParallelExecutorConfig {
            max_concurrent: config.max_concurrent.max(1),
            batch_min_size: config.batch_min_size.max(2),
            ..config
        };
        Self {
            config,
            executor,
            stats: Mutex::new(HashMap::new()),
        }
    }

    /// 执行一组工具调用
    pub async fn execute_batch(
        &self,
        tool_calls: Vec<ToolCallRequest>,
    ) -> Vec<ToolExecutionResult> {
        if tool_calls.is_empty() {
            return Vec::new();
        }

        // 1. 分析依赖关系，构建执行DAG
        let execution_plan = self.analyze_dependencies(&tool_calls);

        // 2. 根据计划执行工具
        let results = match execution_plan {
            ExecutionPlan::Parallel(calls) => self.execute_parallel(calls).await,
            ExecutionPlan::Batched(batches) => self.execute_batched(batches).await,
            ExecutionPlan::Sequential(calls) => self.execute_sequential(calls).await,
        };
        self.update_stats(&results);
        results
    }

    /// 分析依赖关系，构建执行计划
    fn analyze_dependencies(&self, calls: &[ToolCallRequest]) -> ExecutionPlan {
        if calls.len() == 1 {
            return ExecutionPlan::Sequential(calls.to_vec());
        }

        // 检查是否所有工具都可并行化
        let all_parallelizable = calls.iter().all(|c| c.parallelizable);

        if !all_parallelizable {
            // 写入或携带权限的调用是排序屏障。围绕它重新排序读取
            // 可能会改变可观察的文件系统状态，因此保留 provider 的确切顺序。
            return ExecutionPlan::Sequential(calls.to_vec());
        }

        // 分析文件路径依赖
        let dependency_graph = self.build_dependency_graph(calls);

        if dependency_graph.has_dependencies() {
            // 有依赖关系，尝试批量执行
            if self.config.enable_batching && calls.len() >= self.config.batch_min_size {
                let batches = dependency_graph.create_batches();
                ExecutionPlan::Batched(batches)
            } else {
                ExecutionPlan::Sequential(calls.to_vec())
            }
        } else {
            // 无依赖关系，完全并行执行
            ExecutionPlan::Parallel(calls.to_vec())
        }
    }

    /// 构建依赖图
    fn build_dependency_graph(&self, calls: &[ToolCallRequest]) -> DependencyGraph {
        let mut graph = DependencyGraph::new();

        // 为每个调用添加节点
        for (i, call) in calls.iter().enumerate() {
            graph.add_node(i, call.clone());
        }

        // 分析依赖关系
        for i in 0..calls.len() {
            for j in (i + 1)..calls.len() {
                if self.has_dependency(&calls[i], &calls[j]) {
                    graph.add_dependency(i, j);
                }
            }
        }

        graph
    }

    /// 检查两个工具调用是否有依赖关系
    fn has_dependency(&self, call1: &ToolCallRequest, call2: &ToolCallRequest) -> bool {
        // 检查文件路径依赖
        for path1 in &call1.file_dependencies {
            for path2 in &call2.file_dependencies {
                if path1 == path2 {
                    return true;
                }
                // 检查目录包含关系
                if path1.starts_with(path2) || path2.starts_with(path1) {
                    return true;
                }
            }
        }
        false
    }

    /// 并行执行一组工具调用
    async fn execute_parallel(&self, calls: Vec<ToolCallRequest>) -> Vec<ToolExecutionResult> {
        let start_time = Instant::now();
        let semaphore = Arc::new(Semaphore::new(self.config.max_concurrent));
        let mut tasks = Vec::with_capacity(calls.len());
        for call in calls {
            let executor = self.executor.clone();
            let semaphore = semaphore.clone();
            let timeout = Duration::from_secs(self.config.timeout_secs);
            let task_call = call.clone();
            let handle = tokio::spawn(async move {
                let call_start = Instant::now();
                let permit = semaphore
                    .acquire_owned()
                    .await
                    .map_err(|error| error.to_string())?;
                let result = tokio::time::timeout(
                    timeout,
                    executor.execute_tool(&task_call.tool_name, &task_call.arguments),
                )
                .await
                .map_err(|_| {
                    format!(
                        "tool {} timed out after {} seconds",
                        task_call.tool_name,
                        timeout.as_secs()
                    )
                })?;
                drop(permit);
                let duration = call_start.elapsed();
                let (success, result_value, error) = match result {
                    Ok(v) => (true, v, None),
                    Err(e) => (false, Value::String(e.clone()), Some(e)),
                };
                Ok::<_, String>(ToolExecutionResult {
                    call_id: task_call.call_id,
                    tool_name: task_call.tool_name,
                    success,
                    result: result_value,
                    error,
                    duration_ms: duration.as_millis() as u64,
                    execution_mode: ExecutionMode::Parallel,
                })
            });
            tasks.push((call, handle));
        }
        let mut results = Vec::with_capacity(tasks.len());
        for (call, handle) in tasks {
            let result = match handle.await {
                Ok(Ok(result)) => result,
                Ok(Err(error)) => failed_result(&call, error, ExecutionMode::Parallel),
                Err(error) => failed_result(
                    &call,
                    format!("tool task failed: {error}"),
                    ExecutionMode::Parallel,
                ),
            };
            results.push(result);
        }

        tracing::info!(
            "Parallel execution completed: {} calls in {}ms",
            results.len(),
            start_time.elapsed().as_millis()
        );

        results
    }

    /// 批量执行（每组并行）
    async fn execute_batched(
        &self,
        batches: Vec<Vec<ToolCallRequest>>,
    ) -> Vec<ToolExecutionResult> {
        let mut all_results = Vec::new();

        for batch in batches {
            let mut batch_results = self.execute_parallel(batch).await;
            for result in &mut batch_results {
                result.execution_mode = ExecutionMode::Batched;
            }
            all_results.extend(batch_results);
        }

        all_results
    }

    /// 顺序执行
    async fn execute_sequential(&self, calls: Vec<ToolCallRequest>) -> Vec<ToolExecutionResult> {
        let mut results = Vec::with_capacity(calls.len());

        for call in calls {
            let start_time = Instant::now();
            let timeout = Duration::from_secs(self.config.timeout_secs);
            let exec_result = tokio::time::timeout(
                timeout,
                self.executor.execute_tool(&call.tool_name, &call.arguments),
            )
            .await;
            let duration = start_time.elapsed();
            let (success, result_value, error) = match exec_result {
                Ok(Ok(value)) => (true, value, None),
                Ok(Err(error)) => (false, Value::String(error.clone()), Some(error)),
                Err(_) => {
                    let error = format!(
                        "tool {} timed out after {} seconds",
                        call.tool_name,
                        timeout.as_secs()
                    );
                    (false, Value::String(error.clone()), Some(error))
                }
            };

            results.push(ToolExecutionResult {
                call_id: call.call_id.clone(),
                tool_name: call.tool_name.clone(),
                success,
                result: result_value,
                error,
                duration_ms: duration.as_millis() as u64,
                execution_mode: ExecutionMode::Sequential,
            });
        }

        results
    }

    /// 检查工具是否可并行化
    pub fn is_parallelizable(tool_name: &str) -> bool {
        PARALLELIZABLE_TOOLS.contains(&tool_name)
    }

    /// 从工具参数中提取文件路径依赖
    pub fn extract_file_path(tool_name: &str, arguments: &Value) -> Vec<String> {
        let mut paths = Vec::new();

        // 常见的路径参数名
        let path_keys = ["path", "file_path", "file", "directory", "dir", "cwd"];

        for key in path_keys {
            if let Some(path) = arguments.get(key).and_then(|v| v.as_str()) {
                paths.push(path.to_string());
            }
        }

        // 特殊工具的路径提取
        match tool_name {
            "Read" | "Glob" | "Grep" => {
                // 这些工具主要操作文件路径
                if let Some(path) = arguments.get("path").and_then(|v| v.as_str()) {
                    paths.push(path.to_string());
                }
            }
            "Edit" | "Write" => {
                // 编辑和写入工具有明确的文件路径
                if let Some(path) = arguments.get("file_path").and_then(|v| v.as_str()) {
                    paths.push(path.to_string());
                }
            }
            _ => {}
        }

        paths.sort();
        paths.dedup();
        paths
    }

    /// 获取执行统计
    pub fn get_stats(&self) -> HashMap<String, ExecutionStats> {
        self.stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// 更新统计信息
    ///
    /// 内部方法，用于跟踪工具执行统计。
    fn update_stats(&self, results: &[ToolExecutionResult]) {
        let mut stats = self
            .stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for result in results {
            let entry = stats.entry(result.tool_name.clone()).or_default();
            let previous_successes = (entry.success_rate * entry.total_calls as f32).round() as u64;
            entry.total_calls = entry.total_calls.saturating_add(1);
            match result.execution_mode {
                ExecutionMode::Parallel | ExecutionMode::Batched => {
                    entry.parallel_calls = entry.parallel_calls.saturating_add(1)
                }
                ExecutionMode::Sequential => {
                    entry.sequential_calls = entry.sequential_calls.saturating_add(1)
                }
            }
            entry.total_time_ms = entry.total_time_ms.saturating_add(result.duration_ms);
            entry.average_time_ms = entry.total_time_ms / entry.total_calls;
            let successes = previous_successes + u64::from(result.success);
            entry.success_rate = successes as f32 / entry.total_calls as f32;
        }
    }
}

fn failed_result(
    call: &ToolCallRequest,
    error: String,
    execution_mode: ExecutionMode,
) -> ToolExecutionResult {
    ToolExecutionResult {
        call_id: call.call_id.clone(),
        tool_name: call.tool_name.clone(),
        success: false,
        result: Value::String(error.clone()),
        error: Some(error),
        duration_ms: 0,
        execution_mode,
    }
}

/// 执行计划
#[derive(Debug)]
enum ExecutionPlan {
    /// 完全并行执行
    Parallel(Vec<ToolCallRequest>),
    /// 批量执行（多组并行）
    Batched(Vec<Vec<ToolCallRequest>>),
    /// 顺序执行
    Sequential(Vec<ToolCallRequest>),
}

/// 依赖图
#[derive(Debug)]
struct DependencyGraph {
    /// 节点 ID -> 原始工具调用
    nodes: HashMap<usize, ToolCallRequest>,
    /// 依赖关系：i -> j 表示j依赖于i
    dependencies: HashMap<usize, HashSet<usize>>,
}

impl DependencyGraph {
    fn new() -> Self {
        Self {
            nodes: HashMap::new(),
            dependencies: HashMap::new(),
        }
    }

    fn add_node(&mut self, id: usize, call: ToolCallRequest) {
        self.nodes.insert(id, call);
    }

    fn add_dependency(&mut self, from: usize, to: usize) {
        self.dependencies.entry(from).or_default().insert(to);
    }

    fn has_dependencies(&self) -> bool {
        !self.dependencies.is_empty()
    }

    /// 创建执行批次
    fn create_batches(&self) -> Vec<Vec<ToolCallRequest>> {
        self.create_batch_indices()
            .into_iter()
            .map(|batch| {
                batch
                    .into_iter()
                    .filter_map(|id| self.nodes.get(&id).cloned())
                    .collect()
            })
            .collect()
    }

    /// 创建执行批次索引（返回每个批次包含的节点ID）
    ///
    /// 用于并行任务调度，将依赖图分解为可并行执行的批次。
    fn create_batch_indices(&self) -> Vec<Vec<usize>> {
        let total_nodes = self.nodes.len();
        if total_nodes == 0 {
            return Vec::new();
        }

        let mut in_degree = self
            .nodes
            .keys()
            .copied()
            .map(|node_id| (node_id, 0usize))
            .collect::<HashMap<_, _>>();
        for dependents in self.dependencies.values() {
            for dependent in dependents {
                if let Some(degree) = in_degree.get_mut(dependent) {
                    *degree = degree.saturating_add(1);
                }
            }
        }

        let mut batches = Vec::new();
        let mut processed = HashSet::new();

        while processed.len() < total_nodes {
            let mut batch: Vec<usize> = self
                .nodes
                .keys()
                .filter(|&&node_id| {
                    !processed.contains(&node_id)
                        && in_degree.get(&node_id).copied().unwrap_or(0) == 0
                })
                .cloned()
                .collect();
            batch.sort_unstable();

            if batch.is_empty() {
                // 生产构建器添加仅向前的边，因此循环是不可能的。
                // 如果未来的调用者违反该规则，则保留剩余的 provider 顺序。
                let mut remaining: Vec<usize> = self
                    .nodes
                    .keys()
                    .filter(|&&n| !processed.contains(&n))
                    .cloned()
                    .collect();
                remaining.sort_unstable();
                for node in remaining {
                    batches.push(vec![node]);
                }
                break;
            }

            batches.push(batch.clone());

            for &node_id in &batch {
                processed.insert(node_id);
                if let Some(deps) = self.dependencies.get(&node_id) {
                    for &dep_id in deps {
                        if let Some(deg) = in_degree.get_mut(&dep_id) {
                            *deg = deg.saturating_sub(1);
                        }
                    }
                }
            }
        }

        batches
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_execution_preserves_order_and_respects_concurrency_limit() {
        let active = std::sync::atomic::AtomicUsize::new(0);
        let peak = std::sync::atomic::AtomicUsize::new(0);
        let values = vec![0usize, 1, 2, 3, 4, 5];
        let results = execute_scoped_preserving_order(&values, 2, |value| {
            let now = active.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            peak.fetch_max(now, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(10));
            active.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            value * 2
        });

        assert_eq!(
            results.into_iter().collect::<Result<Vec<_>, _>>().unwrap(),
            vec![0, 2, 4, 6, 8, 10]
        );
        assert_eq!(peak.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn scoped_owned_execution_moves_non_clone_work_and_preserves_order() {
        let values = vec![Mutex::new(3usize), Mutex::new(1), Mutex::new(2)];
        let results =
            execute_scoped_owned_preserving_order(values, 3, |value| *value.lock().unwrap());
        assert_eq!(
            results.into_iter().collect::<Result<Vec<_>, _>>().unwrap(),
            vec![3, 1, 2]
        );
    }

    #[test]
    fn scoped_execution_contains_worker_panics_and_preserves_other_results() {
        let values = vec![1usize, 2, 3];
        let results = execute_scoped_preserving_order(&values, 3, |value| {
            assert_ne!(*value, 2, "intentional worker panic");
            value * 10
        });
        assert_eq!(results[0], Ok(10));
        assert!(matches!(
            &results[1],
            Err(ScopedExecutionError { index: 1, reason }) if reason.contains("intentional worker panic")
        ));
        assert_eq!(results[2], Ok(30));
    }
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RecordingExecutor {
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
        order: Arc<Mutex<Vec<String>>>,
        delay: Duration,
    }

    struct PendingExecutor;

    impl ToolExecutor for PendingExecutor {
        fn execute_tool(
            &self,
            _tool_name: &str,
            _arguments: &Value,
        ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send>> {
            Box::pin(std::future::pending())
        }
    }

    impl ToolExecutor for RecordingExecutor {
        fn execute_tool(
            &self,
            tool_name: &str,
            _arguments: &Value,
        ) -> Pin<Box<dyn Future<Output = Result<Value, String>> + Send>> {
            let tool_name = tool_name.to_string();
            let active = self.active.clone();
            let max_active = self.max_active.clone();
            let order = self.order.clone();
            let delay = self.delay;
            Box::pin(async move {
                order
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push(tool_name.clone());
                let current = active.fetch_add(1, Ordering::SeqCst) + 1;
                max_active.fetch_max(current, Ordering::SeqCst);
                tokio::time::sleep(delay).await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(Value::String(tool_name))
            })
        }
    }

    fn request(id: &str, name: &str, parallelizable: bool, path: &str) -> ToolCallRequest {
        ToolCallRequest {
            call_id: id.to_string(),
            tool_name: name.to_string(),
            arguments: serde_json::json!({"path": path}),
            parallelizable,
            file_dependencies: vec![path.to_string()],
        }
    }

    fn recording_executor(delay: Duration) -> (Arc<RecordingExecutor>, Arc<AtomicUsize>) {
        let max_active = Arc::new(AtomicUsize::new(0));
        (
            Arc::new(RecordingExecutor {
                active: Arc::new(AtomicUsize::new(0)),
                max_active: max_active.clone(),
                order: Arc::new(Mutex::new(Vec::new())),
                delay,
            }),
            max_active,
        )
    }

    #[test]
    fn test_parallelizable_tools() {
        assert!(ParallelExecutor::is_parallelizable("Read"));
        assert!(ParallelExecutor::is_parallelizable("Glob"));
        assert!(ParallelExecutor::is_parallelizable("Grep"));
        assert!(!ParallelExecutor::is_parallelizable("Edit"));
        assert!(!ParallelExecutor::is_parallelizable("Write"));
        assert!(!ParallelExecutor::is_parallelizable("WebFetch"));
        assert!(!ParallelExecutor::is_parallelizable("WebSearch"));
    }

    #[test]
    fn test_extract_file_path() {
        let args = serde_json::json!({"path": "/tmp/test.txt"});
        let paths = ParallelExecutor::extract_file_path("Read", &args);
        assert_eq!(paths, vec!["/tmp/test.txt"]);

        let args = serde_json::json!({"file_path": "/tmp/output.txt"});
        let paths = ParallelExecutor::extract_file_path("Write", &args);
        assert_eq!(paths, vec!["/tmp/output.txt"]);
    }

    #[test]
    fn dependency_graph_returns_real_calls_in_topological_batches() {
        let (executor, _) = recording_executor(Duration::ZERO);
        let parallel = ParallelExecutor::new(ParallelExecutorConfig::default(), executor);
        let calls = vec![
            request("first", "Read", true, "/repo/shared"),
            request("second", "Grep", true, "/repo/shared"),
            request("independent", "Glob", true, "/repo/other"),
        ];
        let graph = parallel.build_dependency_graph(&calls);
        let batches = graph.create_batches();

        assert_eq!(batches.len(), 2);
        assert_eq!(
            batches[0]
                .iter()
                .map(|call| call.call_id.as_str())
                .collect::<Vec<_>>(),
            vec!["first", "independent"]
        );
        assert_eq!(batches[1][0].call_id, "second");
    }

    #[tokio::test]
    async fn mixed_calls_preserve_provider_order() {
        let (executor, max_active) = recording_executor(Duration::from_millis(1));
        let observed_order = executor.order.clone();
        let parallel = ParallelExecutor::new(ParallelExecutorConfig::default(), executor);
        let calls = vec![
            request("read-before", "ReadBefore", true, "/repo/a"),
            request("write", "Write", false, "/repo/a"),
            request("read-after", "ReadAfter", true, "/repo/a"),
        ];

        let results = parallel.execute_batch(calls).await;

        assert_eq!(
            results
                .iter()
                .map(|result| result.call_id.as_str())
                .collect::<Vec<_>>(),
            vec!["read-before", "write", "read-after"]
        );
        assert_eq!(
            *observed_order
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
            vec!["ReadBefore", "Write", "ReadAfter"]
        );
        assert_eq!(max_active.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn parallel_execution_respects_limit_preserves_results_and_updates_stats() {
        let (executor, max_active) = recording_executor(Duration::from_millis(15));
        let parallel = ParallelExecutor::new(
            ParallelExecutorConfig {
                max_concurrent: 2,
                timeout_secs: 1,
                ..ParallelExecutorConfig::default()
            },
            executor,
        );
        let calls = vec![
            request("a", "ReadA", true, "/repo/a"),
            request("b", "ReadB", true, "/repo/b"),
            request("c", "ReadC", true, "/repo/c"),
        ];

        let results = parallel.execute_batch(calls).await;

        assert_eq!(max_active.load(Ordering::SeqCst), 2);
        assert_eq!(
            results
                .iter()
                .map(|result| result.call_id.as_str())
                .collect::<Vec<_>>(),
            vec!["a", "b", "c"]
        );
        assert!(results.iter().all(|result| result.success));
        let stats = parallel.get_stats();
        assert_eq!(stats["ReadA"].total_calls, 1);
        assert_eq!(stats["ReadB"].parallel_calls, 1);
        assert_eq!(stats["ReadC"].success_rate, 1.0);
    }

    #[tokio::test]
    async fn timeout_is_attributed_to_original_call() {
        let parallel = ParallelExecutor::new(
            ParallelExecutorConfig {
                timeout_secs: 0,
                ..ParallelExecutorConfig::default()
            },
            Arc::new(PendingExecutor),
        );

        let results = parallel
            .execute_batch(vec![request("slow-call", "SlowRead", true, "/repo/slow")])
            .await;

        assert_eq!(results[0].call_id, "slow-call");
        assert_eq!(results[0].tool_name, "SlowRead");
        assert!(!results[0].success);
        assert!(results[0].error.as_deref().unwrap().contains("timed out"));
    }
}
