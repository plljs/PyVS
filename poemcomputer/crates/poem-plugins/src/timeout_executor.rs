//! WASM 超时控制执行器。
//!
//! 实现基于 Codex 模式的 WASM 执行超时控制。
//! 支持：
//! - 可配置的执行超时
//! - 取消令牌（CancellationToken）
//! - 内存限制监控
//! - 错误恢复
//!
//! 文件名称：timeout_executor.rs
//! 作者：JensenLi
//! 时间：2026/6

use crate::WasmPluginConfig;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::Notify;

fn lock_status(lock: &Mutex<ExecutionStatus>) -> MutexGuard<'_, ExecutionStatus> {
    lock.lock().unwrap_or_else(|poisoned| {
        tracing::error!("recovering poisoned WASM execution status lock");
        poisoned.into_inner()
    })
}

/// 简单的取消标志。
#[derive(Debug, Clone)]
pub struct SimpleCancellation {
    cancelled: Arc<AtomicBool>,
    notify: Arc<Notify>,
}

impl SimpleCancellation {
    /// 创建新的取消标志。
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            notify: Arc::new(Notify::new()),
        }
    }

    /// 检查是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// 设置取消状态。
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.notify.notify_waiters();
    }

    /// 重置为未取消状态。
    pub fn reset(&self) {
        self.cancelled.store(false, Ordering::Release);
    }

    /// 等待取消信号；如果已取消则立即返回。
    pub async fn cancelled(&self) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_cancelled() {
                return;
            }
            notified.await;
        }
    }
}

impl Default for SimpleCancellation {
    fn default() -> Self {
        Self::new()
    }
}

/// 执行超时类型。
#[derive(Debug, Clone, Copy)]
pub enum ExecutionTimeout {
    /// 使用配置的超时。
    Configured(Duration),
    /// 无超时（无限等待）。
    Unlimited,
}

impl Default for ExecutionTimeout {
    fn default() -> Self {
        Self::Configured(Duration::from_secs(5))
    }
}

/// 超时执行结果。
#[derive(Debug)]
pub struct TimeoutResult<T> {
    /// 是否成功完成。
    pub success: bool,
    /// 原始结果。
    pub result: Option<T>,
    /// 是否因超时而终止。
    pub timed_out: bool,
    /// 错误信息。
    pub error: Option<String>,
}

/// 带超时的异步执行器。
pub struct TimeoutExecutor<T, F>
where
    F: Future<Output = Result<T, String>>,
{
    /// 执行函数。
    execute: F,
    /// 超时设置。
    timeout: ExecutionTimeout,
    /// 取消令牌。
    cancellation_token: Arc<SimpleCancellation>,
}

impl<T, F> TimeoutExecutor<T, F>
where
    F: Future<Output = Result<T, String>>,
{
    /// 创建新的执行器。
    pub fn new(execute: F, timeout: ExecutionTimeout) -> Self {
        Self {
            execute,
            timeout,
            cancellation_token: Arc::new(SimpleCancellation::new()),
        }
    }

    /// 设置为无限超时。
    pub fn unlimited(execute: F) -> Self {
        Self::new(execute, ExecutionTimeout::Unlimited)
    }

    /// 获取取消令牌。
    pub fn cancellation_token(&self) -> Arc<SimpleCancellation> {
        self.cancellation_token.clone()
    }

    /// 执行并应用超时。
    pub async fn execute_with_timeout(self) -> TimeoutResult<T> {
        let mut execute = Box::pin(self.execute);

        match self.timeout {
            ExecutionTimeout::Unlimited => {
                let cancellation = self.cancellation_token.clone();
                tokio::select! {
                    result = execute.as_mut() => match result {
                        Ok(value) => TimeoutResult {
                            success: true,
                            result: Some(value),
                            timed_out: false,
                            error: None,
                        },
                        Err(err) => TimeoutResult {
                            success: false,
                            result: None,
                            timed_out: false,
                            error: Some(err),
                        },
                    },
                    _ = cancellation.cancelled() => TimeoutResult {
                        success: false,
                        result: None,
                        timed_out: false,
                        error: Some("Execution cancelled".to_string()),
                    },
                }
            }
            ExecutionTimeout::Configured(timeout_duration) => {
                let cancellation = self.cancellation_token.clone();
                tokio::select! {
                    result = execute.as_mut() => match result {
                        Ok(value) => TimeoutResult {
                            success: true,
                            result: Some(value),
                            timed_out: false,
                            error: None,
                        },
                        Err(err) => TimeoutResult {
                            success: false,
                            result: None,
                            timed_out: false,
                            error: Some(err),
                        },
                    },
                    _ = cancellation.cancelled() => TimeoutResult {
                        success: false,
                        result: None,
                        timed_out: false,
                        error: Some("Execution cancelled".to_string()),
                    },
                    _ = tokio::time::sleep(timeout_duration) => TimeoutResult {
                        success: false,
                        result: None,
                        timed_out: true,
                        error: Some(format!(
                            "Execution timed out after {}ms",
                            timeout_duration.as_millis()
                        )),
                    },
                }
            }
        }
    }

    /// 取消执行。
    pub fn cancel(&self) {
        self.cancellation_token.cancel();
    }

    /// 检查是否已取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancellation_token.is_cancelled()
    }
}

/// WASM 超时执行配置。
#[derive(Debug, Clone)]
pub struct WasmTimeoutConfig {
    /// 默认超时（毫秒）。
    pub default_timeout_ms: u64,
    /// 最小超时（毫秒）。
    pub min_timeout_ms: u64,
    /// 最大超时（毫秒）。
    pub max_timeout_ms: u64,
    /// 是否启用内存限制监控。
    pub monitor_memory: bool,
    /// 内存限制（字节）。
    pub memory_limit_bytes: usize,
}

impl Default for WasmTimeoutConfig {
    fn default() -> Self {
        Self {
            default_timeout_ms: 5000,
            min_timeout_ms: 1000,
            max_timeout_ms: 30000,
            monitor_memory: true,
            memory_limit_bytes: 16 * 1024 * 1024, // 16 MB
        }
    }
}

impl WasmTimeoutConfig {
    /// 从插件配置创建。
    pub fn from_plugin_config(config: &WasmPluginConfig) -> Self {
        Self {
            default_timeout_ms: config.max_execution_time,
            min_timeout_ms: 1,
            max_timeout_ms: 30000,
            monitor_memory: true,
            memory_limit_bytes: config.max_memory,
        }
    }

    /// Resolve a requested deadline against a normalized inclusive range.
    pub fn normalized_timeout(&self, requested: Option<Duration>) -> Duration {
        let lower = self.min_timeout_ms.min(self.max_timeout_ms).max(1);
        let upper = self.min_timeout_ms.max(self.max_timeout_ms).max(lower);
        let requested_ms = requested
            .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
            .unwrap_or(self.default_timeout_ms);
        Duration::from_millis(requested_ms.clamp(lower, upper))
    }

    /// Return the enforced store limit when memory monitoring is enabled.
    pub fn enforced_memory_limit(&self) -> Option<usize> {
        self.monitor_memory
            .then_some(self.memory_limit_bytes.max(1))
    }
}

/// WASM 执行上下文。
#[derive(Debug)]
pub struct WasmExecutionContext {
    /// 超时配置。
    timeout_config: WasmTimeoutConfig,
    /// 当前执行状态。
    status: Arc<Mutex<ExecutionStatus>>,
}

impl WasmExecutionContext {
    /// 创建新的执行上下文。
    pub fn new(config: WasmTimeoutConfig) -> Self {
        Self {
            timeout_config: config,
            status: Arc::new(Mutex::new(ExecutionStatus::Pending)),
        }
    }

    /// 获取当前状态。
    pub fn status(&self) -> String {
        let status = lock_status(&self.status);
        status.to_string()
    }

    /// 获取超时配置。
    pub fn timeout_config(&self) -> &WasmTimeoutConfig {
        &self.timeout_config
    }

    /// Build an executor using this context's clamped timeout policy.
    pub fn executor<T, F>(&self, execute: F, requested: Option<Duration>) -> TimeoutExecutor<T, F>
    where
        F: Future<Output = Result<T, String>>,
    {
        TimeoutExecutor::new(
            execute,
            ExecutionTimeout::Configured(self.timeout_config.normalized_timeout(requested)),
        )
    }

    /// Check an observed linear-memory size against the configured limit.
    pub fn permits_memory_usage(&self, bytes: usize) -> bool {
        self.timeout_config
            .enforced_memory_limit()
            .is_none_or(|limit| bytes <= limit)
    }

    /// 开始执行。
    pub fn start(&self) {
        *lock_status(&self.status) = ExecutionStatus::Running;
    }

    /// 标记成功完成。
    pub fn mark_success(&self) {
        *lock_status(&self.status) = ExecutionStatus::Success;
    }

    /// 标记失败。
    pub fn mark_failure(&self, error: String) {
        *lock_status(&self.status) = ExecutionStatus::Failed(error);
    }

    /// 检查是否可以继续执行。
    pub fn can_continue(&self) -> bool {
        let status = lock_status(&self.status);
        matches!(
            *status,
            ExecutionStatus::Pending | ExecutionStatus::Running | ExecutionStatus::Idle
        )
    }
}

/// 执行状态。
#[derive(Debug, Clone)]
pub enum ExecutionStatus {
    /// 待执行。
    Pending,
    /// 正在执行。
    Running,
    /// 成功。
    Success,
    /// 失败。
    Failed(String),
    /// 空闲。
    Idle,
    /// 已取消。
    Cancelled,
}

impl std::fmt::Display for ExecutionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExecutionStatus::Pending => write!(f, "pending"),
            ExecutionStatus::Running => write!(f, "running"),
            ExecutionStatus::Success => write!(f, "success"),
            ExecutionStatus::Failed(_) => write!(f, "failed"),
            ExecutionStatus::Idle => write!(f, "idle"),
            ExecutionStatus::Cancelled => write!(f, "cancelled"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::time::Duration;
    use tokio::time::sleep;

    #[tokio::test]
    async fn test_timeout_executor_success() {
        let executor = TimeoutExecutor::new(
            async { Ok("hello".to_string()) },
            ExecutionTimeout::Configured(Duration::from_secs(1)),
        );

        let result = executor.execute_with_timeout().await;

        assert!(result.success);
        assert_eq!(result.result, Some("hello".to_string()));
        assert!(!result.timed_out);
    }

    #[tokio::test]
    async fn test_timeout_executor_timeout() {
        let delay = Duration::from_secs(2);
        let executor = TimeoutExecutor::new(
            async {
                sleep(delay).await;
                Ok("done")
            },
            ExecutionTimeout::Configured(Duration::from_millis(100)),
        );

        let result = executor.execute_with_timeout().await;

        assert!(!result.success);
        assert!(result.timed_out);
        assert!(result.error.is_some());
    }

    #[tokio::test]
    async fn test_timeout_executor_cancel() {
        let executor = TimeoutExecutor::new(
            async {
                sleep(Duration::from_secs(10)).await;
                Ok("never")
            },
            ExecutionTimeout::Configured(Duration::from_secs(100)),
        );

        executor.cancel();

        let result = executor.execute_with_timeout().await;

        assert!(!result.success);
        assert!(!result.timed_out);
        assert_eq!(result.error.as_deref(), Some("Execution cancelled"));
    }

    #[tokio::test]
    async fn test_unlimited_timeout() {
        let executor = TimeoutExecutor::unlimited(async { Ok("done") });

        let result = executor.execute_with_timeout().await;

        assert!(result.success);
        assert!(!result.timed_out);
    }

    #[tokio::test]
    async fn cancellation_after_start_wakes_finite_and_unlimited_execution() {
        for timeout in [
            ExecutionTimeout::Configured(Duration::from_secs(60)),
            ExecutionTimeout::Unlimited,
        ] {
            let executor = TimeoutExecutor::new(
                async {
                    sleep(Duration::from_secs(60)).await;
                    Ok::<_, String>("never")
                },
                timeout,
            );
            let cancellation = executor.cancellation_token();
            let task = tokio::spawn(executor.execute_with_timeout());
            tokio::task::yield_now().await;
            cancellation.cancel();

            let result = tokio::time::timeout(Duration::from_millis(250), task)
                .await
                .expect("cancellation must wake executor")
                .expect("executor task must not panic");
            assert!(!result.success);
            assert!(!result.timed_out);
            assert_eq!(result.error.as_deref(), Some("Execution cancelled"));
        }
    }

    #[tokio::test]
    async fn wasm_context_clamps_deadline_and_executes_with_policy() {
        let context = WasmExecutionContext::new(WasmTimeoutConfig {
            default_timeout_ms: 500,
            min_timeout_ms: 10,
            max_timeout_ms: 20,
            monitor_memory: true,
            memory_limit_bytes: 64,
        });
        assert_eq!(
            context
                .timeout_config()
                .normalized_timeout(Some(Duration::from_millis(1))),
            Duration::from_millis(10)
        );
        assert_eq!(
            context
                .timeout_config()
                .normalized_timeout(Some(Duration::from_secs(1))),
            Duration::from_millis(20)
        );

        let result = context
            .executor(async { Ok::<_, String>("done") }, None)
            .execute_with_timeout()
            .await;
        assert!(result.success);
    }

    #[test]
    fn wasm_context_enforces_memory_policy_and_normalizes_inverted_range() {
        let context = WasmExecutionContext::new(WasmTimeoutConfig {
            default_timeout_ms: 15,
            min_timeout_ms: 20,
            max_timeout_ms: 10,
            monitor_memory: true,
            memory_limit_bytes: 0,
        });

        assert_eq!(
            context.timeout_config().normalized_timeout(None),
            Duration::from_millis(15)
        );
        assert!(context.permits_memory_usage(1));
        assert!(!context.permits_memory_usage(2));
    }

    #[test]
    fn wasm_execution_context_recovers_poisoned_status_lock() {
        let context = WasmExecutionContext::new(WasmTimeoutConfig::default());
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _status = context.status.lock().expect("initial status lock");
            panic!("poison status");
        }));

        context.start();
        assert_eq!(context.status(), "running");
        assert!(context.can_continue());
        context.mark_success();
        assert_eq!(context.status(), "success");
        assert!(!context.can_continue());
    }
}
