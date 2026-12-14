//! 工具编排模块。
//!
//! 提供并发安全判断、批次分区、超时控制和结果预算。
//! 只读工具可并行执行，写入工具必须串行执行。

use crate::{
    ToolContextModifiers, ToolError, ToolExecution, ToolExecutionControl, ToolProgress,
    ToolRegistry,
};
use poem_i18n::t_with_params;
use poem_protocol::{ToolUse, ToolUseId};
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

/// 编排配置。
///
/// 控制并发执行的行为参数。
#[derive(Debug, Clone)]
pub struct OrchestrationConfig {
    /// 最大并发只读工具数。
    pub max_concurrent_reads: usize,
    /// 单次工具执行超时。
    pub tool_timeout: Duration,
    /// 批次总超时。
    pub batch_timeout: Duration,
    /// 最大结果预算（字节数）。
    pub max_result_bytes: usize,
}

impl Default for OrchestrationConfig {
    /// 默认编排配置。
    fn default() -> Self {
        Self {
            max_concurrent_reads: 4,
            tool_timeout: Duration::from_secs(120),
            batch_timeout: Duration::from_secs(300),
            max_result_bytes: 1024 * 1024,
        }
    }
}

/// 工具批次。
///
/// 将工具调用分为只读批次和写入批次。
#[derive(Debug, Clone)]
pub struct ToolBatch {
    /// 只读工具调用（可并行执行）。
    pub read_only: Vec<ToolUse>,
    /// 写入工具调用（必须串行执行）。
    pub write: Vec<ToolUse>,
    /// 原始工具调用顺序。
    ///
    /// TS `runTools` 可以并发启动安全工具，但回灌给模型的 tool_result 必须按 assistant
    /// 消息中的 tool_use 顺序排列，不能按完成顺序或 HashMap 迭代顺序输出。
    pub ordered_tool_use_ids: Vec<ToolUseId>,
}

impl ToolBatch {
    /// 创建空批次。
    pub fn new() -> Self {
        Self {
            read_only: Vec::new(),
            write: Vec::new(),
            ordered_tool_use_ids: Vec::new(),
        }
    }

    /// 判断批次是否为空。
    pub fn is_empty(&self) -> bool {
        self.read_only.is_empty() && self.write.is_empty()
    }

    /// 总工具调用数。
    pub fn len(&self) -> usize {
        self.ordered_tool_use_ids.len()
    }
}

impl Default for ToolBatch {
    fn default() -> Self {
        Self::new()
    }
}

/// 编排结果。
///
/// 包含所有工具执行的结果和进度事件。
#[derive(Debug, Clone)]
pub struct OrchestrationResult {
    /// 工具执行结果映射（tool_use_id -> result）。
    pub results: HashMap<String, ToolExecution>,
    /// 按原始 tool_use 顺序排列的工具执行结果。
    ///
    /// 调用方应优先使用该字段生成模型回灌消息；`results` 仅保留按 ID 查找的兼容面。
    pub ordered_results: Vec<ToolExecution>,
    /// 是否有超时。
    pub has_timeout: bool,
    /// 总执行时长。
    pub total_duration: Duration,
}

/// 工具编排器。
///
/// 编排器负责将工具调用分批、并发执行只读工具、串行执行写入工具。
pub struct Orchestrator<'a> {
    /// 工具注册表引用。
    registry: &'a ToolRegistry,
    /// 编排配置。
    config: OrchestrationConfig,
}

impl<'a> Orchestrator<'a> {
    /// 创建编排器。
    ///
    /// `registry` 是工具注册表；`config` 是编排配置。
    pub fn new(registry: &'a ToolRegistry, config: OrchestrationConfig) -> Self {
        Self { registry, config }
    }

    /// 将工具调用分批。
    ///
    /// `tool_uses` 是待执行的工具调用列表；返回值按只读/写入分类。
    pub fn partition(&self, tool_uses: &[ToolUse]) -> ToolBatch {
        let mut batch = ToolBatch::new();
        for tool_use in tool_uses {
            batch.ordered_tool_use_ids.push(tool_use.id.clone());
            match self.registry.find(&tool_use.name) {
                Some(tool) => {
                    if tool.is_read_only(tool_use) {
                        batch.read_only.push(tool_use.clone());
                    } else {
                        batch.write.push(tool_use.clone());
                    }
                }
                None => {
                    // 未注册工具归入写入批次，串行执行时会报错
                    batch.write.push(tool_use.clone());
                }
            }
        }
        batch
    }

    /// 执行批次。
    ///
    /// `batch` 是待执行批次；`progress_callback` 是进度回调。
    /// 返回值包含所有工具执行结果。
    /// 写入工具串行执行，只读工具并发执行（使用线程并发，最多 max_concurrent_reads 个）。
    pub fn execute_batch<F>(
        &self,
        batch: &ToolBatch,
        mut progress_callback: F,
    ) -> OrchestrationResult
    where
        F: FnMut(&ToolProgress),
    {
        let started_at = Instant::now();
        let mut results = HashMap::new();
        let mut has_timeout = false;

        // 先串行执行写入工具
        for tool_use in &batch.write {
            match self.execute_single_with_deadline(tool_use, started_at) {
                (Ok(mut execution), timed_out) => {
                    has_timeout |= timed_out;
                    enforce_result_budget(&mut execution, self.config.max_result_bytes);
                    for progress in &execution.progress {
                        progress_callback(progress);
                    }
                    results.insert(tool_use.id.as_str().to_string(), execution);
                }
                (Err(error), timed_out) => {
                    has_timeout |= timed_out;
                    let mut execution = error_execution(tool_use, error);
                    enforce_result_budget(&mut execution, self.config.max_result_bytes);
                    for progress in &execution.progress {
                        progress_callback(progress);
                    }
                    results.insert(tool_use.id.as_str().to_string(), execution);
                }
            }
        }

        // 再并发执行只读工具
        if !batch.read_only.is_empty() {
            let concurrent_results =
                self.execute_read_only_concurrent(&batch.read_only, started_at);
            for (tool_use_id, execution, timed_out) in concurrent_results {
                has_timeout |= timed_out;
                for progress in &execution.progress {
                    progress_callback(progress);
                }
                results.insert(tool_use_id, execution);
            }
        }

        let ordered_results = ordered_results_from_map(&batch.ordered_tool_use_ids, &results);

        OrchestrationResult {
            results,
            ordered_results,
            has_timeout,
            total_duration: started_at.elapsed(),
        }
    }

    /// 并发执行只读工具。
    ///
    /// `tool_uses` 是只读工具调用列表；返回值是 (tool_use_id, execution) 映射。
    /// 使用 `std::thread::scope` 实现真正的线程并发执行。
    /// 并发度由 `max_concurrent_reads` 控制（通过分批实现）。
    /// 结果按原始 tool_use 顺序返回，对齐 TS 实现。
    fn execute_read_only_concurrent(
        &self,
        tool_uses: &[ToolUse],
        batch_started_at: Instant,
    ) -> Vec<(String, ToolExecution, bool)> {
        if tool_uses.is_empty() {
            return Vec::new();
        }

        let max_concurrent = self.config.max_concurrent_reads.max(1);
        let mut all_results = Vec::with_capacity(tool_uses.len());

        // 使用 thread::scope 实现真正的并行执行
        // 按 max_concurrent_reads 分批，每批内的工具并行执行
        for (chunk_start, chunk) in tool_uses.chunks(max_concurrent).enumerate() {
            let chunk_results = std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(chunk.len());
                for (offset, tool_use) in chunk.iter().enumerate() {
                    // 计算全局索引：chunk_start * max_concurrent + offset
                    let original_index = chunk_start * max_concurrent + offset;
                    let tool_use_id = tool_use.id.clone();
                    let tool_use_id_text = tool_use.id.as_str().to_string();
                    let tool_name = tool_use.name.clone();

                    let handle = scope.spawn(move || {
                        let (result, timed_out) =
                            self.execute_single_with_deadline(tool_use, batch_started_at);
                        let mut execution = match result {
                            Ok(execution) => execution,
                            Err(error) => error_execution(tool_use, error),
                        };
                        enforce_result_budget(&mut execution, self.config.max_result_bytes);
                        (original_index, tool_use_id_text, execution, timed_out)
                    });
                    handles.push((original_index, tool_use_id, tool_name, handle));
                }
                handles
                    .into_iter()
                    .map(
                        |(index, tool_use_id, tool_name, handle)| match handle.join() {
                            Ok(result) => result,
                            Err(_) => (
                                index,
                                tool_use_id.as_str().to_string(),
                                ToolExecution {
                                    result: poem_protocol::ToolResult::new(
                                        tool_use_id.clone(),
                                        t_with_params(
                                            "tools.toolExecutionPanic",
                                            &[("tool", &tool_name)],
                                        ),
                                        true,
                                    ),
                                    progress: vec![ToolProgress::new(
                                        tool_use_id,
                                        format!("{tool_name}:panic"),
                                    )],
                                    model_messages: Vec::new(),
                                    context_modifiers: ToolContextModifiers::default(),
                                },
                                false,
                            ),
                        },
                    )
                    .collect::<Vec<_>>()
            });
            all_results.extend(chunk_results);
        }

        // 按原始索引排序，保持顺序
        all_results.sort_by_key(|(index, _, _, _)| *index);
        all_results
            .into_iter()
            .map(|(_, id, exec, timed_out)| (id, exec, timed_out))
            .collect()
    }

    fn execute_single_with_deadline(
        &self,
        tool_use: &ToolUse,
        batch_started_at: Instant,
    ) -> (Result<ToolExecution, ToolError>, bool) {
        let Some(batch_remaining) = self
            .config
            .batch_timeout
            .checked_sub(batch_started_at.elapsed())
        else {
            return (
                Err(ToolError::TimedOut {
                    tool_name: tool_use.name.clone(),
                }),
                true,
            );
        };
        let timeout = self.config.tool_timeout.min(batch_remaining);
        if timeout.is_zero() {
            return (
                Err(ToolError::TimedOut {
                    tool_name: tool_use.name.clone(),
                }),
                true,
            );
        }

        let control = ToolExecutionControl::new();
        let timer_control = control.clone();
        let (completed_tx, completed_rx) = std::sync::mpsc::channel();
        let timer = std::thread::spawn(move || {
            if completed_rx.recv_timeout(timeout).is_err() {
                timer_control.timeout();
            }
        });
        let started_at = Instant::now();
        let mut result = catch_unwind(AssertUnwindSafe(|| {
            self.registry.execute_with_control(tool_use, &control)
        }))
        .unwrap_or_else(|_| {
            tracing::error!(tool = %tool_use.name, "tool panicked during orchestrated execution");
            Err(ToolError::Unsupported {
                tool_name: tool_use.name.clone(),
                reason: "tool panicked during execution".to_string(),
            })
        });
        let _ = completed_tx.send(());
        let _ = timer.join();
        let timed_out = control.is_timed_out() || started_at.elapsed() >= timeout;
        if timed_out && !matches!(result, Err(ToolError::TimedOut { .. })) {
            result = Err(ToolError::TimedOut {
                tool_name: tool_use.name.clone(),
            });
        }
        (result, timed_out)
    }
}

fn error_execution(tool_use: &ToolUse, error: ToolError) -> ToolExecution {
    let status = if matches!(error, ToolError::TimedOut { .. }) {
        "timeout"
    } else {
        "error"
    };
    ToolExecution {
        result: poem_protocol::ToolResult::new(
            tool_use.id.clone(),
            t_with_params("tools.toolExecutionError", &[("error", &error.to_string())]),
            true,
        ),
        progress: vec![ToolProgress::new(
            tool_use.id.clone(),
            format!("{}:{status}", tool_use.name),
        )],
        model_messages: Vec::new(),
        context_modifiers: ToolContextModifiers::default(),
    }
}

fn enforce_result_budget(execution: &mut ToolExecution, max_bytes: usize) {
    const MARKER: &str = "\n[tool result truncated]";
    if execution.result.content.len() <= max_bytes {
        return;
    }
    if max_bytes == 0 {
        execution.result.content.clear();
        return;
    }
    let marker = if max_bytes >= MARKER.len() {
        MARKER
    } else {
        ""
    };
    let mut keep = max_bytes.saturating_sub(marker.len());
    while keep > 0 && !execution.result.content.is_char_boundary(keep) {
        keep -= 1;
    }
    execution.result.content.truncate(keep);
    execution.result.content.push_str(marker);
}

fn ordered_results_from_map(
    ordered_tool_use_ids: &[ToolUseId],
    results: &HashMap<String, ToolExecution>,
) -> Vec<ToolExecution> {
    ordered_tool_use_ids
        .iter()
        .filter_map(|id| results.get(id.as_str()).cloned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EchoTool, Tool, ToolRegistry};
    use poem_protocol::ToolUseId;

    struct PanicTool;

    struct SlowTool;

    impl Tool for SlowTool {
        fn name(&self) -> &str {
            "SlowTool"
        }

        fn is_read_only(&self, _tool_use: &ToolUse) -> bool {
            true
        }

        fn execute(&self, tool_use: &ToolUse) -> Result<ToolExecution, ToolError> {
            std::thread::sleep(Duration::from_millis(30));
            Ok(ToolExecution::new(
                poem_protocol::ToolResult::new(tool_use.id.clone(), "late", false),
                Vec::new(),
            ))
        }
    }

    struct LargeTool;

    impl Tool for LargeTool {
        fn name(&self) -> &str {
            "LargeTool"
        }

        fn is_read_only(&self, _tool_use: &ToolUse) -> bool {
            true
        }

        fn execute(&self, tool_use: &ToolUse) -> Result<ToolExecution, ToolError> {
            Ok(ToolExecution::new(
                poem_protocol::ToolResult::new(tool_use.id.clone(), "数".repeat(100), false),
                Vec::new(),
            ))
        }
    }

    impl Tool for PanicTool {
        fn name(&self) -> &str {
            "PanicTool"
        }

        fn is_read_only(&self, _tool_use: &ToolUse) -> bool {
            true
        }

        fn execute(&self, _tool_use: &ToolUse) -> Result<ToolExecution, ToolError> {
            panic!("simulated third-party tool panic")
        }
    }

    /// 创建测试注册表。
    fn test_registry() -> ToolRegistry {
        let mut registry = ToolRegistry::new();
        registry.register(Box::new(EchoTool));
        registry
    }

    /// 校验批次分区正确区分只读和写入工具。
    #[test]
    fn partition_separates_read_and_write() {
        let registry = test_registry();
        let orchestrator = Orchestrator::new(&registry, OrchestrationConfig::default());
        let tool_uses = vec![ToolUse::new(ToolUseId::new("t1").unwrap(), "Echo", "{}").unwrap()];
        let batch = orchestrator.partition(&tool_uses);
        // Echo 是只读工具
        assert_eq!(batch.read_only.len(), 1);
        assert_eq!(batch.write.len(), 0);
    }

    /// 校验编排器可以执行批次。
    #[test]
    fn orchestrator_executes_batch() {
        let registry = test_registry();
        let orchestrator = Orchestrator::new(&registry, OrchestrationConfig::default());
        let tool_uses = vec![ToolUse::new(ToolUseId::new("t1").unwrap(), "Echo", "{}").unwrap()];
        let batch = orchestrator.partition(&tool_uses);
        let mut progress_count = 0;
        let result = orchestrator.execute_batch(&batch, |_| progress_count += 1);
        assert_eq!(result.results.len(), 1);
        assert_eq!(result.ordered_results.len(), 1);
        assert!(!result.has_timeout);
        assert!(progress_count > 0);
    }

    /// 校验未注册工具会报错。
    #[test]
    fn orchestrator_handles_missing_tool() {
        let registry = test_registry();
        let orchestrator = Orchestrator::new(&registry, OrchestrationConfig::default());
        let tool_uses = vec![ToolUse::new(ToolUseId::new("t1").unwrap(), "Missing", "{}").unwrap()];
        let batch = orchestrator.partition(&tool_uses);
        let result = orchestrator.execute_batch(&batch, |_| {});
        assert_eq!(result.results.len(), 1);
        // 结果应该是错误
        let execution = result.results.values().next().unwrap();
        assert!(execution.result.is_error);
    }

    /// 校验工具结果按原始 tool_use 顺序回灌，而不是按写入/只读执行分区或 HashMap 顺序。
    #[test]
    fn orchestrator_preserves_original_tool_result_order_for_model_feedback() {
        let registry = test_registry();
        let orchestrator = Orchestrator::new(&registry, OrchestrationConfig::default());
        let tool_uses = vec![
            ToolUse::new(ToolUseId::new("read-1").unwrap(), "Echo", r#"{"n":1}"#).unwrap(),
            ToolUse::new(ToolUseId::new("write-missing").unwrap(), "Missing", "{}").unwrap(),
            ToolUse::new(ToolUseId::new("read-2").unwrap(), "Echo", r#"{"n":2}"#).unwrap(),
        ];
        let batch = orchestrator.partition(&tool_uses);

        assert_eq!(
            batch
                .ordered_tool_use_ids
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            vec!["read-1", "write-missing", "read-2"]
        );

        let result = orchestrator.execute_batch(&batch, |_| {});
        assert_eq!(result.results.len(), 3);
        assert_eq!(
            result
                .ordered_results
                .iter()
                .map(|execution| execution.result.tool_use_id.as_str())
                .collect::<Vec<_>>(),
            vec!["read-1", "write-missing", "read-2"]
        );
        assert!(!result.ordered_results[0].result.is_error);
        assert!(result.ordered_results[1].result.is_error);
        assert!(!result.ordered_results[2].result.is_error);
    }

    /// 校验并发执行时结果按原始顺序返回。
    #[test]
    fn concurrent_execution_preserves_order() {
        let registry = test_registry();
        let config = OrchestrationConfig {
            max_concurrent_reads: 4, // 允许并行
            batch_timeout: std::time::Duration::from_secs(30),
            max_result_bytes: 1024 * 1024,
            tool_timeout: std::time::Duration::from_secs(60),
        };
        let orchestrator = Orchestrator::new(&registry, config);

        // 创建多个工具调用
        let tool_uses: Vec<ToolUse> = (0..10)
            .map(|i| {
                ToolUse::new(
                    ToolUseId::new(&format!("echo-{}", i)).unwrap(),
                    "Echo",
                    &format!(r#"{{"n":{}}}"#, i),
                )
                .unwrap()
            })
            .collect();

        let batch = orchestrator.partition(&tool_uses);
        assert_eq!(batch.read_only.len(), 10);

        let result = orchestrator.execute_batch(&batch, |_| {});

        // 验证结果顺序
        assert_eq!(result.ordered_results.len(), 10);
        for (i, execution) in result.ordered_results.iter().enumerate() {
            assert_eq!(execution.result.tool_use_id.as_str(), format!("echo-{}", i));
        }
    }

    #[test]
    fn panicking_read_only_tool_becomes_ordered_error_result() {
        let mut registry = test_registry();
        registry.register(Box::new(PanicTool));
        let orchestrator = Orchestrator::new(&registry, OrchestrationConfig::default());
        let tool_uses = vec![
            ToolUse::new(ToolUseId::new("before").unwrap(), "Echo", "{}").unwrap(),
            ToolUse::new(ToolUseId::new("panic").unwrap(), "PanicTool", "{}").unwrap(),
            ToolUse::new(ToolUseId::new("after").unwrap(), "Echo", "{}").unwrap(),
        ];

        let result = orchestrator.execute_batch(&orchestrator.partition(&tool_uses), |_| {});
        assert_eq!(result.ordered_results.len(), 3);
        assert_eq!(
            result.ordered_results[1].result.tool_use_id.as_str(),
            "panic"
        );
        assert!(result.ordered_results[1].result.is_error);
        assert!(
            result.ordered_results[1]
                .result
                .content
                .contains("panicked")
        );
        assert!(!result.ordered_results[2].result.is_error);
    }

    #[test]
    fn tool_deadline_returns_paired_timeout_result() {
        let mut registry = test_registry();
        registry.register(Box::new(SlowTool));
        let orchestrator = Orchestrator::new(
            &registry,
            OrchestrationConfig {
                tool_timeout: Duration::from_millis(5),
                batch_timeout: Duration::from_secs(1),
                ..OrchestrationConfig::default()
            },
        );
        let tool_use = ToolUse::new(ToolUseId::new("slow").unwrap(), "SlowTool", "{}").unwrap();

        let result = orchestrator.execute_batch(&orchestrator.partition(&[tool_use]), |_| {});

        assert!(result.has_timeout);
        assert_eq!(result.ordered_results.len(), 1);
        assert!(result.ordered_results[0].result.is_error);
        assert!(
            result.ordered_results[0]
                .result
                .content
                .contains("0xP0002042")
        );
    }

    #[test]
    fn result_budget_is_utf8_safe_and_applies_to_model_feedback() {
        let mut registry = test_registry();
        registry.register(Box::new(LargeTool));
        let orchestrator = Orchestrator::new(
            &registry,
            OrchestrationConfig {
                max_result_bytes: 31,
                ..OrchestrationConfig::default()
            },
        );
        let tool_use = ToolUse::new(ToolUseId::new("large").unwrap(), "LargeTool", "{}").unwrap();

        let result = orchestrator.execute_batch(&orchestrator.partition(&[tool_use]), |_| {});

        let content = &result.ordered_results[0].result.content;
        assert!(content.len() <= 31);
        assert!(content.ends_with("[tool result truncated]"));
    }

    #[test]
    fn expired_batch_still_pairs_every_tool_use_with_a_timeout() {
        let registry = test_registry();
        let orchestrator = Orchestrator::new(
            &registry,
            OrchestrationConfig {
                batch_timeout: Duration::ZERO,
                ..OrchestrationConfig::default()
            },
        );
        let tool_uses = vec![
            ToolUse::new(ToolUseId::new("one").unwrap(), "Echo", "{}").unwrap(),
            ToolUse::new(ToolUseId::new("two").unwrap(), "Missing", "{}").unwrap(),
        ];

        let result = orchestrator.execute_batch(&orchestrator.partition(&tool_uses), |_| {});

        assert!(result.has_timeout);
        assert_eq!(result.ordered_results.len(), 2);
        assert!(
            result
                .ordered_results
                .iter()
                .all(|execution| execution.result.is_error)
        );
    }
}
