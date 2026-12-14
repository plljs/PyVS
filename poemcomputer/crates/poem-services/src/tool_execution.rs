//! 工具执行服务。
//!
//! 本模块对齐 TS `services/tools/toolExecution.ts`，提供工具执行功能。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 重试策略。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryPolicy {
    /// 最大重试次数。
    pub max_retries: usize,
    /// 重试间隔（毫秒）。
    pub retry_interval_ms: u64,
    /// 是否指数退避。
    pub exponential_backoff: bool,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            retry_interval_ms: 1000,
            exponential_backoff: true,
        }
    }
}

/// 工具执行状态。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToolExecutionState {
    /// 等待中。
    Pending,
    /// 执行中。
    Running,
    /// 完成。
    Completed,
    /// 失败。
    Failed(String),
    /// 取消。
    Cancelled,
    /// 重试中。
    Retrying(usize),
}

/// 工具执行请求。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecutionRequest {
    /// 工具名称。
    pub tool_name: String,
    /// 输入 JSON。
    pub input_json: String,
    /// 超时时间（秒）。
    pub timeout_secs: u64,
    /// 重试策略。
    pub retry_policy: Option<RetryPolicy>,
}

impl ToolExecutionRequest {
    /// 创建执行请求。
    pub fn new(tool_name: impl Into<String>, input_json: impl Into<String>) -> Self {
        Self {
            tool_name: tool_name.into(),
            input_json: input_json.into(),
            timeout_secs: 30,
            retry_policy: None,
        }
    }

    /// 设置超时时间。
    pub fn with_timeout(mut self, secs: u64) -> Self {
        self.timeout_secs = secs;
        self
    }

    /// 设置重试策略。
    pub fn with_retry(mut self, policy: RetryPolicy) -> Self {
        self.retry_policy = Some(policy);
        self
    }
}

/// 工具执行结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecutionResult {
    /// 状态。
    pub state: ToolExecutionState,
    /// 输出。
    pub output: Option<String>,
    /// 错误。
    pub error: Option<String>,
    /// 执行时间（毫秒）。
    pub duration_ms: u64,
    /// 重试次数。
    pub retry_count: usize,
    /// 执行 ID。
    pub execution_id: String,
}

/// 工具执行配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolExecutionConfig {
    /// 默认超时时间（秒）。
    pub default_timeout_secs: u64,
    /// 最大并发执行数。
    pub max_concurrent: usize,
    /// 默认重试策略。
    pub default_retry_policy: RetryPolicy,
    /// 是否启用执行追踪。
    pub enable_tracing: bool,
}

impl Default for ToolExecutionConfig {
    fn default() -> Self {
        Self {
            default_timeout_secs: 30,
            max_concurrent: 5,
            default_retry_policy: RetryPolicy::default(),
            enable_tracing: true,
        }
    }
}

/// 工具执行服务。
#[derive(Debug)]
pub struct ToolExecutionService {
    /// 配置。
    config: ToolExecutionConfig,
    /// 执行历史。
    history: Vec<ToolExecutionResult>,
    /// 当前运行中的执行数。
    running_count: usize,
    /// 取消的执行 ID。
    cancelled_ids: Vec<String>,
    /// 工具统计。
    tool_stats: HashMap<String, ToolStats>,
    /// 执行 ID 到工具名的映射。
    ///
    /// 旧 TS 执行链路直接持有 tool.name；Rust 这里不能从 execution_id 字符串反推，
    /// 否则带下划线的工具名或外部构造的结果会污染统计。
    execution_tools: HashMap<String, String>,
    /// 执行 ID 单调序号。
    ///
    /// 时间戳在快速连续启动时可能碰撞，序号用于保证同一进程内 ID 唯一。
    next_execution_seq: u64,
}

/// 工具统计。
#[derive(Debug, Clone, Default)]
struct ToolStats {
    total_calls: usize,
    success_count: usize,
    failure_count: usize,
    total_duration_ms: u64,
}

impl ToolExecutionService {
    /// 创建工具执行服务。
    pub fn new(config: ToolExecutionConfig) -> Self {
        Self {
            config,
            history: Vec::new(),
            running_count: 0,
            cancelled_ids: Vec::new(),
            tool_stats: HashMap::new(),
            execution_tools: HashMap::new(),
            next_execution_seq: 0,
        }
    }

    /// 检查是否可以执行新任务。
    pub fn can_execute(&self) -> bool {
        self.running_count < self.config.max_concurrent
    }

    /// 开始执行。
    pub fn start_execution(&mut self, request: &ToolExecutionRequest) -> Option<String> {
        if !self.can_execute() {
            return None;
        }
        self.running_count += 1;
        self.next_execution_seq = self.next_execution_seq.saturating_add(1);
        let execution_id = format!(
            "exec_{}_{}_{}",
            request.tool_name,
            chrono::Utc::now().timestamp_millis(),
            self.next_execution_seq
        );
        self.execution_tools
            .insert(execution_id.clone(), request.tool_name.clone());
        Some(execution_id)
    }

    /// 完成执行。
    pub fn complete_execution(&mut self, result: ToolExecutionResult) {
        if self.running_count > 0 {
            self.running_count -= 1;
        }

        // 更新统计。优先使用 start_execution 记录的真实工具名；直接记录外部结果时使用 unknown。
        let tool_name = self
            .execution_tools
            .remove(&result.execution_id)
            .unwrap_or_else(|| "unknown".to_string());
        let stats = self.tool_stats.entry(tool_name).or_default();
        stats.total_calls += 1;
        match &result.state {
            ToolExecutionState::Completed => stats.success_count += 1,
            ToolExecutionState::Failed(_) => stats.failure_count += 1,
            _ => {}
        }
        stats.total_duration_ms += result.duration_ms;

        self.history.push(result);
    }

    /// 取消执行。
    pub fn cancel_execution(&mut self, execution_id: &str) -> bool {
        if !self.cancelled_ids.contains(&execution_id.to_string()) {
            self.cancelled_ids.push(execution_id.to_string());
            true
        } else {
            false
        }
    }

    /// 检查是否已取消。
    pub fn is_cancelled(&self, execution_id: &str) -> bool {
        self.cancelled_ids.contains(&execution_id.to_string())
    }

    /// 获取配置。
    pub fn config(&self) -> &ToolExecutionConfig {
        &self.config
    }

    /// 获取执行历史。
    pub fn history(&self) -> &[ToolExecutionResult] {
        &self.history
    }

    /// 获取当前运行数。
    pub fn running_count(&self) -> usize {
        self.running_count
    }

    /// 记录执行结果。
    pub fn record_execution(&mut self, result: ToolExecutionResult) {
        self.complete_execution(result);
    }

    /// 获取工具统计。
    pub fn get_tool_stats(&self, tool_name: &str) -> Option<(usize, usize, usize, u64)> {
        self.tool_stats.get(tool_name).map(|s| {
            (
                s.total_calls,
                s.success_count,
                s.failure_count,
                s.total_duration_ms,
            )
        })
    }

    /// 获取平均执行时间。
    pub fn average_duration(&self, tool_name: &str) -> Option<u64> {
        self.tool_stats.get(tool_name).and_then(|s| {
            if s.total_calls > 0 {
                Some(s.total_duration_ms / s.total_calls as u64)
            } else {
                None
            }
        })
    }

    /// 清空历史。
    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    /// 清空取消列表。
    pub fn clear_cancelled(&mut self) {
        self.cancelled_ids.clear();
    }

    /// 获取指定执行 ID 对应的工具名。
    ///
    /// 返回值用于测试和诊断；完成执行后映射会被移除，防止长期积累。
    pub fn execution_tool_name(&self, execution_id: &str) -> Option<&str> {
        self.execution_tools
            .get(execution_id)
            .map(std::string::String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_execution_service() {
        let config = ToolExecutionConfig::default();
        let mut service = ToolExecutionService::new(config);
        assert_eq!(service.config().default_timeout_secs, 30);
        service.record_execution(ToolExecutionResult {
            state: ToolExecutionState::Completed,
            output: Some("test".to_string()),
            error: None,
            duration_ms: 100,
            retry_count: 0,
            execution_id: "exec_Read_123".to_string(),
        });
        assert_eq!(service.history().len(), 1);
    }

    #[test]
    fn tool_execution_concurrent_limit() {
        let config = ToolExecutionConfig {
            max_concurrent: 2,
            ..Default::default()
        };
        let mut service = ToolExecutionService::new(config);
        assert!(service.can_execute());

        let req = ToolExecutionRequest::new("Read", "{}");
        service.start_execution(&req);
        service.start_execution(&req);
        assert!(!service.can_execute());
    }

    #[test]
    fn tool_execution_cancel() {
        let config = ToolExecutionConfig::default();
        let mut service = ToolExecutionService::new(config);
        let req = ToolExecutionRequest::new("Write", "{}");
        let id = service.start_execution(&req).unwrap();
        assert!(service.cancel_execution(&id));
        assert!(service.is_cancelled(&id));
    }

    #[test]
    fn tool_execution_request_builder() {
        let req = ToolExecutionRequest::new("Read", r#"{"file_path":"test.rs"}"#)
            .with_timeout(60)
            .with_retry(RetryPolicy {
                max_retries: 5,
                retry_interval_ms: 2000,
                exponential_backoff: true,
            });
        assert_eq!(req.timeout_secs, 60);
        assert!(req.retry_policy.is_some());
    }

    #[test]
    fn tool_execution_stats() {
        let config = ToolExecutionConfig::default();
        let mut service = ToolExecutionService::new(config);
        service.record_execution(ToolExecutionResult {
            state: ToolExecutionState::Completed,
            output: Some("ok".to_string()),
            error: None,
            duration_ms: 100,
            retry_count: 0,
            execution_id: "exec_Read_1".to_string(),
        });
        service.record_execution(ToolExecutionResult {
            state: ToolExecutionState::Failed("err".to_string()),
            output: None,
            error: Some("err".to_string()),
            duration_ms: 50,
            retry_count: 1,
            execution_id: "exec_Read_2".to_string(),
        });
        let stats = service.get_tool_stats("unknown");
        assert!(stats.is_some());
    }

    #[test]
    fn tool_execution_stats_use_registered_tool_name_not_id_parsing() {
        let config = ToolExecutionConfig::default();
        let mut service = ToolExecutionService::new(config);
        let req = ToolExecutionRequest::new("mcp__demo_server__read_file", "{}");
        let id = service.start_execution(&req).unwrap();
        assert_eq!(
            service.execution_tool_name(&id),
            Some("mcp__demo_server__read_file")
        );
        service.complete_execution(ToolExecutionResult {
            state: ToolExecutionState::Completed,
            output: Some("ok".to_string()),
            error: None,
            duration_ms: 42,
            retry_count: 0,
            execution_id: id.clone(),
        });
        assert!(service.execution_tool_name(&id).is_none());
        assert!(
            service
                .get_tool_stats("mcp__demo_server__read_file")
                .is_some()
        );
        assert!(service.get_tool_stats("mcp").is_none());
    }

    #[test]
    fn start_execution_generates_unique_ids_in_same_millisecond_window() {
        let config = ToolExecutionConfig {
            max_concurrent: 3,
            ..Default::default()
        };
        let mut service = ToolExecutionService::new(config);
        let req = ToolExecutionRequest::new("Read", "{}");
        let first = service.start_execution(&req).unwrap();
        let second = service.start_execution(&req).unwrap();
        assert_ne!(first, second);
    }
}
