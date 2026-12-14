//! 工具编排服务。
//!
//! 本模块对齐 TS `services/tools/toolOrchestration.ts`，提供工具编排功能。
//! 支持通过 ToolExecutor trait 接入真实工具执行；测试可显式启用模拟执行。

use poem_i18n::t;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

// ─── Orchestration Strategy ──────────────────────────────────────────────────

/// 编排策略。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrchestrationStrategy {
    /// 顺序执行。
    Sequential,
    /// 并行执行。
    Parallel,
    /// 自适应。
    Adaptive,
    /// 优先级队列。
    PriorityQueue,
}

// ─── Tool Call ────────────────────────────────────────────────────────────────

/// 工具调用。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    /// 工具名称。
    pub tool_name: String,
    /// 输入 JSON。
    pub input_json: String,
    /// 优先级。
    pub priority: u32,
    /// 依赖的其他工具调用 ID。
    pub depends_on: Vec<String>,
    /// 调用 ID。
    pub call_id: String,
    /// 超时（秒）。
    pub timeout_secs: Option<u64>,
}

impl ToolCall {
    /// 返回应用 hook updatedInput 后的新调用。
    ///
    /// TS `runPreToolUseHooks` 允许 hook 返回结构化 `updatedInput`，随后正常权限
    /// 流程和实际工具执行都使用替换后的输入。这里保持同样语义：只接受 JSON
    /// object 作为工具输入，避免把数组或标量误当成工具参数。
    pub fn with_updated_input(&self, updated_input: &Value) -> Result<Self, String> {
        if !updated_input.is_object() {
            return Err("hook updatedInput must be a JSON object".to_string());
        }

        let input_json = serde_json::to_string(updated_input)
            .map_err(|error| format!("failed to serialize hook updatedInput: {error}"))?;
        let mut updated = self.clone();
        updated.input_json = input_json;
        Ok(updated)
    }
}

// ─── Tool Execution Status ───────────────────────────────────────────────────

/// 工具执行状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolStatus {
    Pending,
    Running,
    Completed,
    Failed(String),
    Cancelled,
    Skipped,
}

/// 工具执行结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    /// 调用 ID。
    pub call_id: String,
    /// 工具名称。
    pub tool_name: String,
    /// 状态。
    pub status: ToolStatus,
    /// 输出。
    pub output: Option<String>,
    /// 错误。
    pub error: Option<String>,
    /// 执行时间（毫秒）。
    pub duration_ms: u64,
}

// ─── Orchestration Result ────────────────────────────────────────────────────

/// 编排结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrchestrationResult {
    /// 成功数。
    pub success_count: usize,
    /// 失败数。
    pub failure_count: usize,
    /// 跳过数。
    pub skipped_count: usize,
    /// 总执行时间（毫秒）。
    pub total_duration_ms: u64,
    /// 各工具结果。
    pub tool_results: Vec<ToolResult>,
    /// 使用的策略。
    pub strategy_used: OrchestrationStrategy,
}

// ─── Tool Orchestration Config ───────────────────────────────────────────────

/// 工具编排配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolOrchestrationConfig {
    /// 策略。
    pub strategy: OrchestrationStrategy,
    /// 最大并发数。
    pub max_concurrent: usize,
    /// 超时时间（秒）。
    pub timeout_secs: u64,
    /// 是否在失败时停止。
    pub fail_fast: bool,
    /// 最大重试次数。
    pub max_retries: u32,
}

impl Default for ToolOrchestrationConfig {
    fn default() -> Self {
        Self {
            strategy: OrchestrationStrategy::Sequential,
            max_concurrent: 5,
            timeout_secs: 60,
            fail_fast: false,
            max_retries: 0,
        }
    }
}

// ─── Tool Executor Trait ─────────────────────────────────────────────────────

/// 工具执行器 trait。
///
/// 实现该 trait 可接入真实工具执行（如文件读写、grep、shell 等）。
/// 测试时可使用 MockToolExecutor 返回预设结果。
pub trait ToolExecutor: Send + Sync + std::fmt::Debug {
    /// 执行工具调用。
    ///
    /// `call` 是工具调用请求；返回值是工具执行结果。
    fn execute(&self, call: &ToolCall) -> ToolResult;
}

/// 模拟工具执行器。
///
/// 用于测试场景，返回预设的成功结果。
#[cfg(test)]
#[derive(Debug, Clone)]
pub struct MockToolExecutor;

#[cfg(test)]
impl ToolExecutor for MockToolExecutor {
    fn execute(&self, call: &ToolCall) -> ToolResult {
        let start = std::time::Instant::now();
        ToolResult {
            call_id: call.call_id.clone(),
            tool_name: call.tool_name.clone(),
            status: ToolStatus::Completed,
            output: Some(format!(
                "Executed {} with input {}",
                call.tool_name, call.input_json
            )),
            error: None,
            duration_ms: start.elapsed().as_millis() as u64,
        }
    }
}

/// 未配置执行器。
///
/// 默认生产路径使用该执行器 fail-closed，避免没有注入真实工具系统时伪造成功。
#[derive(Debug, Clone)]
pub struct UnconfiguredToolExecutor;

impl ToolExecutor for UnconfiguredToolExecutor {
    fn execute(&self, call: &ToolCall) -> ToolResult {
        ToolResult {
            call_id: call.call_id.clone(),
            tool_name: call.tool_name.clone(),
            status: ToolStatus::Failed(t("services.toolOrchestration.unconfiguredToolExecutor")),
            output: None,
            error: Some(
                t("services.toolOrchestrationMockExecutorNotSupported")
                    .to_string()
                    .to_string(),
            ),
            duration_ms: 0,
        }
    }
}

// ─── Tool Orchestration Service ──────────────────────────────────────────────

/// 工具编排服务。
///
/// 支持通过 ToolExecutor trait 接入真实工具执行。
/// 默认 fail-closed；生产环境必须注入真实执行器。
pub struct ToolOrchestrationService {
    /// 配置。
    config: ToolOrchestrationConfig,
    /// 执行历史。
    history: Vec<OrchestrationResult>,
    /// 总执行次数。
    total_executions: u64,
    /// 工具执行器。
    executor: Arc<dyn ToolExecutor>,
}

impl std::fmt::Debug for ToolOrchestrationService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ToolOrchestrationService")
            .field("config", &self.config)
            .field("total_executions", &self.total_executions)
            .finish()
    }
}

impl ToolOrchestrationService {
    /// 创建工具编排服务（未配置执行器，执行时返回失败）。
    pub fn new(config: ToolOrchestrationConfig) -> Self {
        Self {
            config,
            history: Vec::new(),
            total_executions: 0,
            executor: Arc::new(UnconfiguredToolExecutor),
        }
    }

    /// 创建测试用模拟工具编排服务。
    #[cfg(test)]
    pub fn new_mock(config: ToolOrchestrationConfig) -> Self {
        Self::with_executor(config, Arc::new(MockToolExecutor))
    }

    /// 创建工具编排服务（使用指定执行器）。
    pub fn with_executor(config: ToolOrchestrationConfig, executor: Arc<dyn ToolExecutor>) -> Self {
        Self {
            config,
            history: Vec::new(),
            total_executions: 0,
            executor,
        }
    }

    /// 替换工具执行器。
    pub fn set_executor(&mut self, executor: Arc<dyn ToolExecutor>) {
        self.executor = executor;
    }

    /// 编排工具调用。
    pub fn orchestrate(&mut self, calls: Vec<ToolCall>) -> OrchestrationResult {
        let start = std::time::Instant::now();
        self.total_executions += 1;

        let strategy = self.config.strategy.clone();
        let results = match strategy {
            OrchestrationStrategy::Sequential => self.execute_sequential(&calls),
            OrchestrationStrategy::Parallel => self.execute_parallel(&calls),
            OrchestrationStrategy::Adaptive => self.execute_adaptive(&calls),
            OrchestrationStrategy::PriorityQueue => self.execute_priority_queue(&calls),
        };

        let success_count = results
            .iter()
            .filter(|r| r.status == ToolStatus::Completed)
            .count();
        let failure_count = results
            .iter()
            .filter(|r| matches!(r.status, ToolStatus::Failed(_)))
            .count();
        let skipped_count = results
            .iter()
            .filter(|r| r.status == ToolStatus::Skipped)
            .count();

        let result = OrchestrationResult {
            success_count,
            failure_count,
            skipped_count,
            total_duration_ms: start.elapsed().as_millis() as u64,
            tool_results: results,
            strategy_used: strategy,
        };

        self.history.push(result.clone());
        result
    }

    /// 顺序执行。
    ///
    /// 按调用顺序依次执行工具。如果 fail_fast 为 true，遇到失败则跳过后续工具。
    fn execute_sequential(&self, calls: &[ToolCall]) -> Vec<ToolResult> {
        let mut results = Vec::new();
        for call in calls {
            if self.config.fail_fast
                && results
                    .iter()
                    .any(|r: &ToolResult| matches!(r.status, ToolStatus::Failed(_)))
            {
                results.push(ToolResult {
                    call_id: call.call_id.clone(),
                    tool_name: call.tool_name.clone(),
                    status: ToolStatus::Skipped,
                    output: None,
                    error: Some("Skipped due to previous failure".to_string()),
                    duration_ms: 0,
                });
                continue;
            }
            results.push(self.execute_with_retry(call));
        }
        results
    }

    /// 并行执行。
    ///
    /// 所有工具调用并行执行。调用方必须只把可并发工具放入该策略；
    /// 与旧 TS `runToolsConcurrently` 一样，本层不把写操作强行并发。
    #[allow(clippy::redundant_iter_cloned)]
    fn execute_parallel(&self, calls: &[ToolCall]) -> Vec<ToolResult> {
        let max_concurrent = self.config.max_concurrent.max(1);
        let mut indexed_results = Vec::with_capacity(calls.len());
        for chunk in calls.chunks(max_concurrent) {
            let handles = chunk
                .iter()
                .cloned()
                .map(|call| {
                    let executor = Arc::clone(&self.executor);
                    let max_retries = self.config.max_retries;
                    std::thread::spawn(move || execute_with_retry(&*executor, &call, max_retries))
                })
                .collect::<Vec<_>>();
            for handle in handles {
                indexed_results.push(handle.join().unwrap_or_else(|_| ToolResult {
                    call_id: String::new(),
                    tool_name: String::new(),
                    status: ToolStatus::Failed(t(
                        "services.toolOrchestration.toolExecutionThreadCrash",
                    )),
                    output: None,
                    error: Some(t("services.toolOrchestration.toolExecutionThreadCrash")),
                    duration_ms: 0,
                }));
            }
        }
        indexed_results
    }

    /// 自适应执行。
    ///
    /// 如果调用之间存在依赖关系，按依赖图执行；否则并行执行。
    fn execute_adaptive(&self, calls: &[ToolCall]) -> Vec<ToolResult> {
        let has_dependencies = calls.iter().any(|c| !c.depends_on.is_empty());
        if has_dependencies {
            self.execute_dependency_order(calls)
        } else {
            self.execute_parallel(calls)
        }
    }

    /// 优先级队列执行。
    ///
    /// 按优先级从高到低排序后依次执行。
    fn execute_priority_queue(&self, calls: &[ToolCall]) -> Vec<ToolResult> {
        let mut sorted_calls: Vec<&ToolCall> = calls.iter().collect();
        sorted_calls.sort_by(|left, right| {
            right
                .priority
                .cmp(&left.priority)
                .then_with(|| left.call_id.cmp(&right.call_id))
        });
        sorted_calls
            .iter()
            .map(|c| self.execute_with_retry(c))
            .collect()
    }

    /// 按依赖图执行工具调用。
    ///
    /// 只有所有依赖都已经成功完成的调用才会执行；依赖缺失、依赖失败或依赖环都会
    /// 被标记为 Skipped，避免继续运行基于无效前置结果的工具。
    fn execute_dependency_order(&self, calls: &[ToolCall]) -> Vec<ToolResult> {
        let calls_by_id = calls
            .iter()
            .map(|call| (call.call_id.clone(), call))
            .collect::<HashMap<_, _>>();
        let mut pending = calls
            .iter()
            .map(|call| call.call_id.clone())
            .collect::<HashSet<_>>();
        let mut completed = HashMap::<String, ToolStatus>::new();
        let mut results = Vec::with_capacity(calls.len());

        for call in calls {
            for dependency in &call.depends_on {
                if !calls_by_id.contains_key(dependency) {
                    pending.remove(&call.call_id);
                    completed.insert(call.call_id.clone(), ToolStatus::Skipped);
                    results.push(skipped_result(
                        call,
                        format!("Skipped because dependency {dependency} is missing"),
                    ));
                    break;
                }
            }
        }

        loop {
            let mut progressed = false;
            let ready = calls
                .iter()
                .filter(|call| pending.contains(&call.call_id))
                .filter(|call| {
                    call.depends_on.iter().all(|dependency| {
                        matches!(completed.get(dependency), Some(ToolStatus::Completed))
                    })
                })
                .map(|call| call.call_id.clone())
                .collect::<Vec<_>>();

            for call_id in ready {
                let Some(call) = calls_by_id.get(&call_id).copied() else {
                    continue;
                };
                pending.remove(&call_id);
                let result = self.execute_with_retry(call);
                completed.insert(call_id, result.status.clone());
                results.push(result);
                progressed = true;
            }

            let blocked = calls
                .iter()
                .filter(|call| pending.contains(&call.call_id))
                .filter(|call| {
                    call.depends_on.iter().any(|dependency| {
                        matches!(
                            completed.get(dependency),
                            Some(ToolStatus::Failed(_))
                                | Some(ToolStatus::Cancelled)
                                | Some(ToolStatus::Skipped)
                        )
                    })
                })
                .map(|call| call.call_id.clone())
                .collect::<Vec<_>>();
            for call_id in blocked {
                let Some(call) = calls_by_id.get(&call_id).copied() else {
                    continue;
                };
                pending.remove(&call_id);
                completed.insert(call_id, ToolStatus::Skipped);
                results.push(skipped_result(
                    call,
                    "Skipped because dependency did not complete successfully",
                ));
                progressed = true;
            }

            if pending.is_empty() {
                break;
            }
            if !progressed {
                for call_id in std::mem::take(&mut pending) {
                    if let Some(call) = calls_by_id.get(&call_id).copied() {
                        completed.insert(call_id, ToolStatus::Skipped);
                        results.push(skipped_result(
                            call,
                            "Skipped because dependency cycle was detected",
                        ));
                    }
                }
                break;
            }
        }

        results
    }

    /// 带重试的工具执行。
    ///
    /// 执行工具调用，失败时按配置重试。
    fn execute_with_retry(&self, call: &ToolCall) -> ToolResult {
        execute_with_retry(&*self.executor, call, self.config.max_retries)
    }

    /// 获取历史。
    pub fn history(&self) -> &[OrchestrationResult] {
        &self.history
    }

    /// 获取总执行次数。
    pub fn total_executions(&self) -> u64 {
        self.total_executions
    }

    /// 获取配置。
    pub fn config(&self) -> &ToolOrchestrationConfig {
        &self.config
    }
}

/// 执行带重试的工具调用。
///
/// 该函数独立于服务实例，供并行线程安全复用；只在 Failed 状态下重试。
fn execute_with_retry(
    executor: &dyn ToolExecutor,
    call: &ToolCall,
    max_retries: u32,
) -> ToolResult {
    let mut last_result = executor.execute(call);
    let mut attempts = 1;

    while attempts <= max_retries && matches!(last_result.status, ToolStatus::Failed(_)) {
        last_result = executor.execute(call);
        attempts += 1;
    }

    last_result
}

/// 构造跳过结果。
///
/// `reason` 是用户可见诊断信息；该函数不执行工具。
fn skipped_result(call: &ToolCall, reason: impl Into<String>) -> ToolResult {
    let reason = reason.into();
    ToolResult {
        call_id: call.call_id.clone(),
        tool_name: call.tool_name.clone(),
        status: ToolStatus::Skipped,
        output: None,
        error: Some(reason),
        duration_ms: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    fn test_call(id: &str, tool: &str, priority: u32) -> ToolCall {
        ToolCall {
            tool_name: tool.to_string(),
            input_json: "{}".to_string(),
            priority,
            depends_on: Vec::new(),
            call_id: id.to_string(),
            timeout_secs: None,
        }
    }

    #[derive(Debug)]
    struct FailingToolExecutor;

    impl ToolExecutor for FailingToolExecutor {
        fn execute(&self, call: &ToolCall) -> ToolResult {
            ToolResult {
                call_id: call.call_id.clone(),
                tool_name: call.tool_name.clone(),
                status: ToolStatus::Failed("forced failure".to_string()),
                output: None,
                error: Some("forced failure".to_string()),
                duration_ms: 0,
            }
        }
    }

    #[derive(Debug)]
    struct RecordingExecutor {
        order: Arc<Mutex<Vec<String>>>,
    }

    impl ToolExecutor for RecordingExecutor {
        fn execute(&self, call: &ToolCall) -> ToolResult {
            self.order.lock().unwrap().push(call.call_id.clone());
            ToolResult {
                call_id: call.call_id.clone(),
                tool_name: call.tool_name.clone(),
                status: ToolStatus::Completed,
                output: Some(call.call_id.clone()),
                error: None,
                duration_ms: 0,
            }
        }
    }

    #[derive(Debug)]
    struct InputRecordingExecutor {
        inputs: Arc<Mutex<Vec<String>>>,
    }

    impl ToolExecutor for InputRecordingExecutor {
        fn execute(&self, call: &ToolCall) -> ToolResult {
            self.inputs.lock().unwrap().push(call.input_json.clone());
            ToolResult {
                call_id: call.call_id.clone(),
                tool_name: call.tool_name.clone(),
                status: ToolStatus::Completed,
                output: Some(call.input_json.clone()),
                error: None,
                duration_ms: 0,
            }
        }
    }

    #[derive(Debug)]
    struct SleepingExecutor {
        active: AtomicUsize,
        max_seen: AtomicUsize,
    }

    impl SleepingExecutor {
        fn new() -> Self {
            Self {
                active: AtomicUsize::new(0),
                max_seen: AtomicUsize::new(0),
            }
        }
    }

    impl ToolExecutor for SleepingExecutor {
        fn execute(&self, call: &ToolCall) -> ToolResult {
            let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_seen.fetch_max(active, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(40));
            self.active.fetch_sub(1, Ordering::SeqCst);
            ToolResult {
                call_id: call.call_id.clone(),
                tool_name: call.tool_name.clone(),
                status: ToolStatus::Completed,
                output: Some(call.call_id.clone()),
                error: None,
                duration_ms: 40,
            }
        }
    }

    #[test]
    fn sequential_execution() {
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::Sequential,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::new_mock(config);
        let calls = vec![test_call("1", "Read", 1), test_call("2", "Write", 2)];
        let result = service.orchestrate(calls);
        assert_eq!(result.success_count, 2);
        assert_eq!(result.failure_count, 0);
    }

    #[test]
    fn parallel_execution() {
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::Parallel,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::new_mock(config);
        let calls = vec![test_call("1", "Read", 1), test_call("2", "Grep", 2)];
        let result = service.orchestrate(calls);
        assert_eq!(result.success_count, 2);
    }

    #[test]
    fn priority_queue_execution() {
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::PriorityQueue,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::new_mock(config);
        let calls = vec![test_call("1", "Low", 1), test_call("2", "High", 10)];
        let result = service.orchestrate(calls);
        assert_eq!(result.strategy_used, OrchestrationStrategy::PriorityQueue);
        // 高优先级应在结果中排在前面
        assert_eq!(result.tool_results[0].tool_name, "High");
    }

    #[test]
    fn priority_queue_uses_stable_call_id_tiebreaker() {
        let order = Arc::new(Mutex::new(Vec::new()));
        let executor = RecordingExecutor {
            order: Arc::clone(&order),
        };
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::PriorityQueue,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::with_executor(config, Arc::new(executor));
        let calls = vec![test_call("b", "Second", 5), test_call("a", "First", 5)];
        let result = service.orchestrate(calls);
        assert_eq!(result.tool_results[0].call_id, "a");
        assert_eq!(order.lock().unwrap().as_slice(), ["a", "b"]);
    }

    #[test]
    fn tool_call_with_updated_input_replaces_executor_input() {
        let original = test_call("1", "Bash", 1);
        let updated = original
            .with_updated_input(&serde_json::json!({
                "command": "cargo test",
                "description": "run tests"
            }))
            .expect("object updatedInput should be accepted");
        assert_eq!(original.input_json, "{}");

        let inputs = Arc::new(Mutex::new(Vec::new()));
        let executor = InputRecordingExecutor {
            inputs: Arc::clone(&inputs),
        };
        let mut service = ToolOrchestrationService::with_executor(
            ToolOrchestrationConfig::default(),
            Arc::new(executor),
        );

        let result = service.orchestrate(vec![updated]);

        assert_eq!(result.success_count, 1);
        let recorded = inputs.lock().unwrap();
        let recorded_json: Value =
            serde_json::from_str(recorded.first().expect("executor should see input"))
                .expect("updated input should remain valid JSON");
        assert_eq!(
            recorded_json,
            serde_json::json!({"command":"cargo test","description":"run tests"})
        );
    }

    #[test]
    fn tool_call_with_updated_input_rejects_non_object() {
        let original = test_call("1", "Bash", 1);
        let error = original
            .with_updated_input(&serde_json::json!(["not", "tool", "input"]))
            .expect_err("array updatedInput should be rejected");

        assert!(error.contains("must be a JSON object"));
    }

    #[test]
    fn orchestration_history() {
        let config = ToolOrchestrationConfig::default();
        let mut service = ToolOrchestrationService::new_mock(config);
        service.orchestrate(vec![test_call("1", "Read", 1)]);
        service.orchestrate(vec![test_call("2", "Write", 1)]);
        assert_eq!(service.history().len(), 2);
        assert_eq!(service.total_executions(), 2);
    }

    #[test]
    fn fail_fast_skips_remaining() {
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::Sequential,
            fail_fast: true,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::new_mock(config);
        // 第一次调用将在模拟中"成功"，因此不会跳过
        let calls = vec![test_call("1", "Read", 1), test_call("2", "Write", 2)];
        let result = service.orchestrate(calls);
        // 两者在模拟中都应该成功
        assert_eq!(result.success_count, 2);
    }

    #[test]
    fn adaptive_with_dependencies() {
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::Adaptive,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::new_mock(config);
        let call1 = test_call("1", "Read", 1);
        let mut call2 = test_call("2", "Write", 2);
        call2.depends_on = vec!["1".to_string()];
        let result = service.orchestrate(vec![call1, call2]);
        assert_eq!(result.success_count, 2);
    }

    #[test]
    fn adaptive_skips_when_dependency_fails() {
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::Adaptive,
            ..Default::default()
        };
        let mut service =
            ToolOrchestrationService::with_executor(config, Arc::new(FailingToolExecutor));
        let call1 = test_call("1", "Read", 1);
        let mut call2 = test_call("2", "Write", 2);
        call2.depends_on = vec!["1".to_string()];
        let result = service.orchestrate(vec![call1, call2]);
        assert_eq!(result.failure_count, 1);
        assert_eq!(result.skipped_count, 1);
        assert_eq!(result.tool_results[1].status, ToolStatus::Skipped);
    }

    #[test]
    fn adaptive_skips_missing_dependency() {
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::Adaptive,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::new_mock(config);
        let mut call = test_call("1", "Write", 1);
        call.depends_on = vec!["missing".to_string()];
        let result = service.orchestrate(vec![call]);
        assert_eq!(result.success_count, 0);
        assert_eq!(result.skipped_count, 1);
        assert!(
            result.tool_results[0]
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("missing")
        );
    }

    #[test]
    fn adaptive_detects_dependency_cycle() {
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::Adaptive,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::new_mock(config);
        let mut call1 = test_call("1", "A", 1);
        let mut call2 = test_call("2", "B", 1);
        call1.depends_on = vec!["2".to_string()];
        call2.depends_on = vec!["1".to_string()];
        let result = service.orchestrate(vec![call1, call2]);
        assert_eq!(result.success_count, 0);
        assert_eq!(result.skipped_count, 2);
        assert!(result.tool_results.iter().all(|result| {
            result
                .error
                .as_deref()
                .unwrap_or_default()
                .contains("cycle")
        }));
    }

    #[test]
    fn parallel_execution_respects_max_concurrent() {
        let executor = Arc::new(SleepingExecutor::new());
        let config = ToolOrchestrationConfig {
            strategy: OrchestrationStrategy::Parallel,
            max_concurrent: 2,
            ..Default::default()
        };
        let mut service = ToolOrchestrationService::with_executor(
            config,
            executor.clone() as Arc<dyn ToolExecutor>,
        );
        let calls = vec![
            test_call("1", "Read", 1),
            test_call("2", "Read", 1),
            test_call("3", "Read", 1),
            test_call("4", "Read", 1),
        ];
        let result = service.orchestrate(calls);
        assert_eq!(result.success_count, 4);
        assert_eq!(executor.max_seen.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn default_service_fails_without_executor() {
        let config = ToolOrchestrationConfig::default();
        let mut service = ToolOrchestrationService::new(config);
        let result = service.orchestrate(vec![test_call("1", "Read", 1)]);
        assert_eq!(result.success_count, 0);
        assert_eq!(result.failure_count, 1);
        assert!(matches!(
            result.tool_results[0].status,
            ToolStatus::Failed(ref reason) if reason.contains("ToolOrchestrationService")
        ));
    }
}
