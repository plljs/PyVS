//! 并行执行引擎。
//!
//! 学习 OpenDev 的 parallel execution，支持：
//! - 并行 subagent 执行
//! - 只读工具并行化
//! - 流式早期执行

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use tokio::sync::Semaphore;

/// 并行策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ParallelPolicy {
    /// 顺序执行。
    Sequential,
    /// 并行执行。
    Parallel,
    /// 批量并行（用于只读工具）。
    BatchedParallel,
}

/// 并行执行器。
///
/// 管理并发任务执行，支持：
/// - 最大并发数限制
/// - 信号量控制
/// - 只读工具自动并行
pub struct ParallelExecutor {
    /// 最大并发数。
    max_concurrent: usize,
    /// 信号量。
    semaphore: Arc<Semaphore>,
    /// 只读工具集合。
    read_only_tools: HashSet<&'static str>,
}

/// 可并行化的只读工具列表。
pub static PARALLELIZABLE_TOOLS: &[&str] = &[
    "Read",
    "Glob",
    "Grep",
    "TaskList",
    "search_tools",
    "find_symbol",
    "find_referencing_symbols",
    "LSP",
];

impl ParallelExecutor {
    /// 创建新的并行执行器。
    pub fn new(max_concurrent: usize) -> Self {
        Self {
            max_concurrent,
            semaphore: Arc::new(Semaphore::new(max_concurrent)),
            read_only_tools: PARALLELIZABLE_TOOLS.iter().cloned().collect(),
        }
    }

    /// 创建默认并发数（16）的执行器。
    pub fn default_concurrent() -> Self {
        Self::new(16)
    }

    /// 检查工具是否为只读。
    pub fn is_read_only(&self, tool_name: &str) -> bool {
        self.read_only_tools.contains(tool_name)
    }

    /// 获取并行策略。
    pub fn get_policy(&self, tool_calls: &[serde_json::Value]) -> ParallelPolicy {
        if tool_calls.is_empty() {
            // 没有工具调用时无需获取并行许可，沿用顺序策略。
            return ParallelPolicy::Sequential;
        }

        // 检查是否所有工具都是只读
        let all_read_only = tool_calls.iter().all(|tc| {
            tc.get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
                .map(|n| self.is_read_only(n))
                .unwrap_or(false)
        });

        // 只有多个只读调用才值得成批并行；单个调用不产生并行收益。
        if all_read_only && tool_calls.len() > 1 {
            ParallelPolicy::BatchedParallel
        } else {
            // 读写混合批次必须顺序执行，避免写入改变后续读取所依赖的状态。
            ParallelPolicy::Sequential
        }
    }

    /// 获取信号量（用于获取执行许可）。
    pub fn semaphore(&self) -> Arc<Semaphore> {
        Arc::clone(&self.semaphore)
    }

    /// 获取最大并发数。
    pub fn max_concurrent(&self) -> usize {
        self.max_concurrent
    }

    /// 检查是否可以执行更多任务。
    pub async fn can_execute(&self) -> bool {
        !self.semaphore.is_closed()
    }

    /// 获取当前可用许可数。
    pub fn available_permits(&self) -> usize {
        self.semaphore.available_permits()
    }

    /// 分区工具调用为批次。
    ///
    /// 将连续的只读工具调用分组为批次，以便并行执行。
    pub fn partition_batches(&self, tool_calls: &[serde_json::Value]) -> Vec<Vec<usize>> {
        if tool_calls.is_empty() {
            return Vec::new();
        }

        let mut batches = Vec::new();
        let mut current_batch = Vec::new();

        for (i, tc) in tool_calls.iter().enumerate() {
            let tool_name = tc
                .get("function")
                .and_then(|f| f.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("unknown");

            if self.is_read_only(tool_name) {
                // 连续只读调用共享一个批次，调用方可并行取得各自索引的结果。
                current_batch.push(i);
            } else {
                // 遇到非只读工具，结束当前批次
                if !current_batch.is_empty() {
                    batches.push(std::mem::take(&mut current_batch));
                }
                // 非只读工具单独一个批次
                batches.push(vec![i]);
            }
        }

        if !current_batch.is_empty() {
            batches.push(current_batch);
        }

        batches
    }

    /// 检查是否有并行批次。
    pub fn has_parallel_batches(&self, batches: &[Vec<usize>]) -> bool {
        // 任意批次含两个及以上调用即可触发并行执行路径。
        batches.iter().any(|b| b.len() > 1)
    }
}

impl Default for ParallelExecutor {
    fn default() -> Self {
        Self::default_concurrent()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_tool_call(name: &str) -> serde_json::Value {
        json!({
            "function": {
                "name": name,
                "arguments": {}
            }
        })
    }

    #[test]
    fn is_read_only() {
        let executor = ParallelExecutor::default_concurrent();

        assert!(executor.is_read_only("Read"));
        assert!(executor.is_read_only("Grep"));
        assert!(executor.is_read_only("Glob"));
        assert!(!executor.is_read_only("Write"));
        assert!(!executor.is_read_only("Edit"));
        assert!(!executor.is_read_only("Bash"));
        assert!(!executor.is_read_only("WebFetch"));
        assert!(!executor.is_read_only("WebSearch"));
    }

    #[test]
    fn get_policy_sequential_for_single() {
        let executor = ParallelExecutor::default_concurrent();

        let calls = vec![make_tool_call("Read")];
        assert_eq!(executor.get_policy(&calls), ParallelPolicy::Sequential);
    }

    #[test]
    fn get_policy_batched_for_read_only() {
        let executor = ParallelExecutor::default_concurrent();

        let calls = vec![
            make_tool_call("Read"),
            make_tool_call("Grep"),
            make_tool_call("Glob"),
        ];
        assert_eq!(executor.get_policy(&calls), ParallelPolicy::BatchedParallel);
    }

    #[test]
    fn get_policy_sequential_for_mixed_read_write() {
        let executor = ParallelExecutor::default_concurrent();

        let calls = vec![make_tool_call("Read"), make_tool_call("Write")];
        assert_eq!(executor.get_policy(&calls), ParallelPolicy::Sequential);
    }

    #[test]
    fn partition_batches() {
        let executor = ParallelExecutor::default_concurrent();

        let calls = vec![
            make_tool_call("Read"),  // 0: read-only
            make_tool_call("Grep"),  // 1: read-only
            make_tool_call("Write"), // 2: write
            make_tool_call("Glob"),  // 3: read-only
            make_tool_call("Edit"),  // 4: write
            make_tool_call("Read"),  // 5: read-only
        ];

        let batches = executor.partition_batches(&calls);

        assert_eq!(batches.len(), 5);
        assert_eq!(batches[0], vec![0, 1]); // Read, Grep (parallel)
        assert_eq!(batches[1], vec![2]); // Write (sequential)
        assert_eq!(batches[2], vec![3]); // Glob (single read-only)
        assert_eq!(batches[3], vec![4]); // Edit (sequential)
        assert_eq!(batches[4], vec![5]); // Read starts a new read-only batch
    }

    #[test]
    fn has_parallel_batches() {
        let executor = ParallelExecutor::default_concurrent();

        let batches1 = vec![vec![0, 1], vec![2]];
        assert!(executor.has_parallel_batches(&batches1));

        let batches2 = vec![vec![0], vec![1], vec![2]];
        assert!(!executor.has_parallel_batches(&batches2));
    }

    #[tokio::test]
    async fn semaphore_limits_concurrency() {
        let executor = ParallelExecutor::new(2);
        let semaphore = executor.semaphore();

        // 获取两个许可
        let permit1 = semaphore.acquire().await.unwrap();
        let permit2 = semaphore.acquire().await.unwrap();

        // 第三个应该等待
        assert_eq!(executor.available_permits(), 0);

        // 释放一个
        drop(permit1);
        assert_eq!(executor.available_permits(), 1);

        // 释放另一个
        drop(permit2);
        assert_eq!(executor.available_permits(), 2);
    }
}
