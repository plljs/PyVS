//! ParallelExecutor集成的Coordinator工具执行扩展。
//!
//! 在Coordinator中集成ParallelExecutor，实现智能并行工具执行。

use crate::coordinator::Coordinator;
use async_trait::async_trait;
use futures_util::future::join_all;
use poem_protocol::{ToolResult, ToolUse};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

// ============================================================================
// 公开类型定义
// ============================================================================

/// 可并行化的只读工具列表。
pub const PARALLELIZABLE_TOOLS: &[&str] = &["Read", "Glob", "Grep", "LSP", "TaskList", "TaskGet"];

/// 工具执行模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecutionMode {
    /// 与其他无冲突工具调用并行执行。
    Parallel,
    /// 按顺序单独执行。
    Sequential,
    /// 以批次形式执行。
    Batched,
}

/// 工具调用请求。
#[derive(Debug, Clone)]
pub struct ToolCallRequest {
    /// 工具调用的唯一标识。
    pub call_id: String,
    /// 工具名称。
    pub tool_name: String,
    /// 工具输入参数。
    pub arguments: Value,
    /// 工具是否允许并行执行。
    pub parallelizable: bool,
    /// 工具涉及的文件依赖，用于检测冲突。
    pub file_dependencies: Vec<String>,
}

/// 工具执行结果。
#[derive(Debug, Clone)]
pub struct ToolExecutionResult {
    /// 对应的工具调用标识。
    pub call_id: String,
    /// 工具名称。
    pub tool_name: String,
    /// 工具是否执行成功。
    pub success: bool,
    /// 成功时返回的结果值。
    pub result: Value,
    /// 失败时返回的错误信息。
    pub error: Option<String>,
    /// 工具执行耗时（毫秒）。
    pub duration_ms: u64,
    /// 实际采用的执行模式。
    pub execution_mode: ExecutionMode,
}

/// 执行统计。
#[derive(Debug, Clone, Default)]
pub struct ExecutionStats {
    /// 工具调用总数。
    pub total_calls: u64,
    /// 其中采用并行模式的调用数。
    pub parallel_calls: u64,
    /// 累计执行耗时（毫秒）。
    pub total_time_ms: u64,
}

/// 并行执行器配置。
#[derive(Debug, Clone)]
pub struct ParallelExecutorConfig {
    /// 同时执行的最大工具调用数。
    pub max_concurrent: usize,
    /// 是否启用批处理模式。
    pub enable_batching: bool,
}

#[async_trait]
pub trait CoordinatorToolCallExecutor: Send + Sync {
    /// 执行单个工具调用并返回结果或错误。
    async fn execute(&self, request: &ToolCallRequest) -> Result<Value, String>;
}

impl Default for ParallelExecutorConfig {
    fn default() -> Self {
        Self {
            max_concurrent: 10,
            enable_batching: true,
        }
    }
}

// ============================================================================
// 并行协调器
// ============================================================================

/// ParallelExecutor集成的Coordinator扩展。
pub struct ParallelCoordinator {
    /// 用于提供基础协调能力的Coordinator。
    base_coordinator: Coordinator,
    /// 工具调用标识到Worker标识的映射。
    tool_to_worker: HashMap<String, String>,
    /// 按工具名称记录的执行统计。
    stats: HashMap<String, ExecutionStats>,
    /// 并行执行器配置。
    config: ParallelExecutorConfig,
    /// 实际执行工具调用的可选执行器。
    executor: Option<Arc<dyn CoordinatorToolCallExecutor>>,
}

impl ParallelCoordinator {
    /// 创建并行Coordinator。
    pub fn new(base_coordinator: Coordinator, executor_config: ParallelExecutorConfig) -> Self {
        Self {
            base_coordinator,
            tool_to_worker: HashMap::new(),
            stats: HashMap::new(),
            config: executor_config,
            executor: None,
        }
    }

    /// 设置实际的工具调用执行器。
    pub fn with_executor(mut self, executor: Arc<dyn CoordinatorToolCallExecutor>) -> Self {
        self.executor = Some(executor);
        self
    }

    /// 使用默认配置创建并行Coordinator。
    pub fn default_parallel(base_coordinator: Coordinator) -> Self {
        Self::new(base_coordinator, ParallelExecutorConfig::default())
    }

    /// 执行一组工具调用（智能并行）。
    pub async fn execute_tools_parallel(
        &mut self,
        tool_calls: Vec<ToolCallRequest>,
    ) -> Vec<ToolExecutionResult> {
        tracing::info!("Executing {} tool calls", tool_calls.len());

        let can_run_parallel = parallel_eligibility(&tool_calls);
        let semaphore = Arc::new(tokio::sync::Semaphore::new(
            self.config.max_concurrent.max(1),
        ));
        let executor = self.executor.clone();
        let mut indexed_results = Vec::with_capacity(tool_calls.len());
        let mut parallel = Vec::new();

        for (index, call) in tool_calls.into_iter().enumerate() {
            if can_run_parallel[index] {
                let semaphore = semaphore.clone();
                let executor = executor.clone();
                parallel.push(async move {
                    let _permit = semaphore
                        .acquire_owned()
                        .await
                        .map_err(|error| error.to_string());
                    let result =
                        execute_request(executor.as_ref(), &call, ExecutionMode::Parallel).await;
                    (index, result)
                });
            } else {
                let result =
                    execute_request(executor.as_ref(), &call, ExecutionMode::Sequential).await;
                indexed_results.push((index, result));
            }
        }
        indexed_results.extend(join_all(parallel).await);
        indexed_results.sort_by_key(|(index, _)| *index);
        let results = indexed_results
            .into_iter()
            .map(|(_, result)| result)
            .collect::<Vec<_>>();
        for result in &results {
            let stats = self.stats.entry(result.tool_name.clone()).or_default();
            stats.total_calls += 1;
            stats.parallel_calls += u64::from(result.execution_mode == ExecutionMode::Parallel);
            stats.total_time_ms = stats.total_time_ms.saturating_add(result.duration_ms);
        }
        results
    }

    pub async fn execute_tool(&mut self, tool_call: ToolCallRequest) -> ToolExecutionResult {
        let results = self.execute_tools_parallel(vec![tool_call]).await;
        results.first().cloned().unwrap_or(ToolExecutionResult {
            call_id: "unknown".to_string(),
            tool_name: "unknown".to_string(),
            success: false,
            result: Value::Null,
            error: Some("No result".to_string()),
            duration_ms: 0,
            execution_mode: ExecutionMode::Sequential,
        })
    }

    /// 获取各工具的累计执行统计。
    pub fn get_execution_stats(&self) -> &HashMap<String, ExecutionStats> {
        &self.stats
    }

    /// 判断工具是否属于允许并行执行的只读工具。
    pub fn is_tool_parallelizable(tool_name: &str) -> bool {
        PARALLELIZABLE_TOOLS.contains(&tool_name)
    }

    /// 从工具调用中提取文件依赖路径。
    pub fn extract_tool_dependencies(tool_use: &ToolUse) -> Vec<String> {
        if let Ok(args) = serde_json::from_str::<Value>(&tool_use.input_json) {
            extract_file_path(&tool_use.name, &args)
        } else {
            Vec::new()
        }
    }

    /// 将协议层工具调用转换为并行执行请求。
    pub fn tool_use_to_request(tool_use: &ToolUse) -> ToolCallRequest {
        let args = serde_json::from_str::<Value>(&tool_use.input_json).unwrap_or(Value::Null);
        let file_deps = extract_file_path(&tool_use.name, &args);
        ToolCallRequest {
            call_id: tool_use.id.as_str().to_string(),
            tool_name: tool_use.name.clone(),
            arguments: args,
            parallelizable: Self::is_tool_parallelizable(&tool_use.name),
            file_dependencies: file_deps,
        }
    }

    /// 将内部执行结果转换为协议层工具结果。
    pub fn result_to_tool_result(result: &ToolExecutionResult) -> ToolResult {
        use poem_protocol::ids::ToolUseId;
        let tool_use_id =
            ToolUseId::new(&result.call_id).unwrap_or_else(|_| ToolUseId::generated());
        let content = if result.success {
            serde_json::to_string(&result.result).unwrap_or_else(|_| result.result.to_string())
        } else {
            result
                .error
                .clone()
                .unwrap_or_else(|| "Unknown error".to_string())
        };
        ToolResult {
            structured_output: None,
            tool_use_id,
            content,
            is_error: !result.success,
        }
    }

    /// 批量执行多个Worker的工具调用，并按Worker归类结果。
    pub async fn execute_worker_tools_batch(
        &mut self,
        worker_tool_calls: HashMap<String, Vec<ToolUse>>,
    ) -> HashMap<String, Vec<ToolResult>> {
        let mut all_requests = Vec::new();

        for (worker_id, tool_calls) in &worker_tool_calls {
            for tool_call in tool_calls {
                let request = Self::tool_use_to_request(tool_call);
                self.tool_to_worker
                    .insert(request.call_id.clone(), worker_id.clone());
                all_requests.push(request);
            }
        }

        let results = self.execute_tools_parallel(all_requests).await;

        let mut worker_results: HashMap<String, Vec<ToolResult>> = HashMap::new();
        for result in results {
            if let Some(worker_id) = self.tool_to_worker.get(&result.call_id) {
                let tool_result = Self::result_to_tool_result(&result);
                worker_results
                    .entry(worker_id.clone())
                    .or_default()
                    .push(tool_result);
            }
        }

        self.tool_to_worker.clear();
        worker_results
    }

    /// 获取底层Coordinator的只读引用。
    pub fn base(&self) -> &Coordinator {
        &self.base_coordinator
    }

    /// 获取底层Coordinator的可变引用。
    pub fn base_mut(&mut self) -> &mut Coordinator {
        &mut self.base_coordinator
    }
}

/// 执行单个工具请求，并记录执行耗时与结果状态。
async fn execute_request(
    executor: Option<&Arc<dyn CoordinatorToolCallExecutor>>,
    call: &ToolCallRequest,
    execution_mode: ExecutionMode,
) -> ToolExecutionResult {
    let started = Instant::now();
    let outcome = match executor {
        Some(executor) => executor.execute(call).await,
        None => Err("parallel coordinator has no real tool executor configured".to_string()),
    };
    let (success, result, error) = match outcome {
        Ok(value) => (true, value, None),
        Err(error) => (false, Value::Null, Some(error)),
    };
    ToolExecutionResult {
        call_id: call.call_id.clone(),
        tool_name: call.tool_name.clone(),
        success,
        result,
        error,
        duration_ms: started.elapsed().as_millis() as u64,
        execution_mode,
    }
}

/// 根据工具可并行属性和文件依赖冲突判断执行方式。
fn parallel_eligibility(calls: &[ToolCallRequest]) -> Vec<bool> {
    calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            if !call.parallelizable {
                return false;
            }
            let dependencies = call.file_dependencies.iter().collect::<HashSet<_>>();
            calls.iter().enumerate().all(|(other_index, other)| {
                index == other_index
                    || dependencies.is_disjoint(&other.file_dependencies.iter().collect())
            })
        })
        .collect()
}

// ============================================================================
// 协调器工具执行器适配器
// ============================================================================

/// Coordinator工具执行器适配器。
pub struct CoordinatorToolExecutorAdapter {
    coordinator: Coordinator,
}

impl CoordinatorToolExecutorAdapter {
    /// 创建Coordinator工具执行器适配器。
    pub fn new(coordinator: Coordinator) -> Self {
        Self { coordinator }
    }

    /// 获取适配器持有的Coordinator。
    pub fn coordinator(&self) -> &Coordinator {
        &self.coordinator
    }
}

// ============================================================================
// 辅助函数
// ============================================================================

/// 从工具参数中提取可能涉及的文件路径。
fn extract_file_path(tool_name: &str, args: &Value) -> Vec<String> {
    let mut paths = Vec::new();
    match tool_name {
        "Read" | "Edit" | "Write" => {
            if let Some(path) = args.get("path").and_then(|v| v.as_str()) {
                paths.push(path.to_string());
            }
            if let Some(path) = args.get("file_path").and_then(|v| v.as_str()) {
                paths.push(path.to_string());
            }
        }
        "Glob" | "Grep" => {
            if let Some(pattern) = args.get("pattern").and_then(|v| v.as_str()) {
                paths.push(pattern.to_string());
            }
        }
        _ => {}
    }
    paths
}

// ============================================================================
// 测试
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coordinator::CoordinatorConfig;
    use poem_protocol::ids::ToolUseId;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct ObservedExecutor {
        active: AtomicUsize,
        max_active: AtomicUsize,
    }

    #[async_trait]
    impl CoordinatorToolCallExecutor for ObservedExecutor {
        async fn execute(&self, request: &ToolCallRequest) -> Result<Value, String> {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_active.fetch_max(active, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            self.active.fetch_sub(1, Ordering::SeqCst);
            Ok(Value::String(request.call_id.clone()))
        }
    }

    fn request(id: &str, path: &str) -> ToolCallRequest {
        ToolCallRequest {
            call_id: id.to_string(),
            tool_name: "Read".to_string(),
            arguments: serde_json::json!({"path": path}),
            parallelizable: true,
            file_dependencies: vec![path.to_string()],
        }
    }

    #[test]
    fn test_tool_use_to_request() {
        let tool_use = ToolUse {
            id: ToolUseId::new("call_123".to_string()).unwrap(),
            name: "Read".to_string(),
            input_json: serde_json::json!({"path": "/tmp/test.txt"}).to_string(),
        };

        let request = ParallelCoordinator::tool_use_to_request(&tool_use);
        assert_eq!(request.call_id, "call_123");
        assert_eq!(request.tool_name, "Read");
        assert!(request.parallelizable);
    }

    #[test]
    fn test_is_tool_parallelizable() {
        assert!(ParallelCoordinator::is_tool_parallelizable("Read"));
        assert!(ParallelCoordinator::is_tool_parallelizable("Glob"));
        assert!(!ParallelCoordinator::is_tool_parallelizable("Edit"));
        assert!(!ParallelCoordinator::is_tool_parallelizable("Write"));
        assert!(!ParallelCoordinator::is_tool_parallelizable("WebFetch"));
        assert!(!ParallelCoordinator::is_tool_parallelizable("WebSearch"));
    }

    #[tokio::test]
    async fn parallel_coordinator_fails_closed_without_executor() {
        let mut coordinator =
            ParallelCoordinator::default_parallel(Coordinator::new(CoordinatorConfig::default()));
        let result = coordinator.execute_tool(request("one", "a.txt")).await;

        assert!(!result.success);
        assert!(result.error.unwrap().contains("no real tool executor"));
    }

    #[tokio::test]
    async fn parallel_coordinator_runs_independent_reads_concurrently_in_input_order() {
        let executor = Arc::new(ObservedExecutor {
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        });
        let mut coordinator =
            ParallelCoordinator::default_parallel(Coordinator::new(CoordinatorConfig::default()))
                .with_executor(executor.clone());

        let results = coordinator
            .execute_tools_parallel(vec![request("one", "a.txt"), request("two", "b.txt")])
            .await;

        assert_eq!(executor.max_active.load(Ordering::SeqCst), 2);
        assert_eq!(results[0].call_id, "one");
        assert_eq!(results[1].call_id, "two");
        assert!(
            results
                .iter()
                .all(|result| result.execution_mode == ExecutionMode::Parallel)
        );
    }

    #[tokio::test]
    async fn parallel_coordinator_serializes_conflicting_reads() {
        let executor = Arc::new(ObservedExecutor {
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        });
        let mut coordinator =
            ParallelCoordinator::default_parallel(Coordinator::new(CoordinatorConfig::default()))
                .with_executor(executor.clone());

        let results = coordinator
            .execute_tools_parallel(vec![request("one", "same.txt"), request("two", "same.txt")])
            .await;

        assert_eq!(executor.max_active.load(Ordering::SeqCst), 1);
        assert!(
            results
                .iter()
                .all(|result| result.execution_mode == ExecutionMode::Sequential)
        );
    }
}
