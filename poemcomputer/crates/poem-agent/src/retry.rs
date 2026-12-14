//! Agent通信重试机制模块。
//!
//! 提供Agent间通信的重试逻辑：
//! - 指数退避 + jitter（防惊群）
//! - 可配置的重试上限
//! - 错误分类驱动重试决策：`should_retry()` 判断错误是否可重试
//!
//! `RetryExecutor::execute()`/`execute_async()` 内部调用 `should_retry()`——
//! 永久错误（InvalidInput/NotFound/PermissionDenied/Cancelled）立即失败，
//! 瞬态错误（TimedOut）在预算内按指数退避 + jitter 重试。
//!
//! 文件名称：retry.rs
//! 作者：JensenLi
//! 时间：2026/6

// AgentError 是执行结果的统一错误类型；重试分类只对该类型做精确判断。
use crate::error::AgentError;
// Future/Pin 支持同时接受装箱异步闭包和普通异步工厂。
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};
// 统计信息在异步执行器之间共享，因此使用 Tokio 异步互斥锁保护。
use tokio::sync::Mutex;
// 退避期间异步休眠，不阻塞 Tokio 工作线程。
use tokio::time::sleep;
// 国际化翻译
use poem_i18n::t_with_params;

/// 重试配置。
#[derive(Debug, Clone)]
pub struct RetryConfig {
    /// 最大重试次数。
    pub max_attempts: usize,
    /// 初始重试延迟。
    pub initial_delay: Duration,
    /// 最大重试延迟。
    pub max_delay: Duration,
    /// 退避乘数（指数因子）。
    pub backoff_multiplier: f64,
    /// 应该触发重试的错误类型列表。
    pub retryable_errors: Vec<RetryableErrorType>,
}

impl Default for RetryConfig {
    /// 获取默认重试配置。
    fn default() -> Self {
        Self {
            max_attempts: 3,
            initial_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(10),
            backoff_multiplier: 2.0,
            retryable_errors: vec![
                RetryableErrorType::Timeout,
                RetryableErrorType::ConnectionError,
                RetryableErrorType::TemporaryFailure,
            ],
        }
    }
}

impl RetryConfig {
    /// 创建新的重试配置（使用默认值）。
    pub fn new() -> Self {
        Self::default()
    }

    /// 设置最大重试次数。
    pub fn with_max_attempts(mut self, attempts: usize) -> Self {
        self.max_attempts = attempts.max(1);
        self
    }

    /// 设置初始重试延迟。
    pub fn with_initial_delay(mut self, delay: Duration) -> Self {
        self.initial_delay = delay;
        self
    }

    /// 设置最大重试延迟。
    pub fn with_max_delay(mut self, delay: Duration) -> Self {
        self.max_delay = delay;
        self
    }

    /// 设置退避乘数。
    pub fn with_backoff(mut self, multiplier: f64) -> Self {
        self.backoff_multiplier = multiplier;
        self
    }

    /// 计算指定尝试次数的基础延迟（指数退避，不含随机抖动）。
    ///
    /// # 参数
    /// - `attempt`：当前重试索引，从 0 开始；首次失败使用初始延迟。
    ///
    /// # 返回值
    /// 按指数增长并限制在 `max_delay` 以内的等待时长。
    pub fn delay_for_attempt(&self, attempt: usize) -> Duration {
        let delay_ms =
            self.initial_delay.as_millis() as f64 * self.backoff_multiplier.powi(attempt as i32);
        Duration::from_millis(delay_ms.min(self.max_delay.as_millis() as f64) as u64)
    }
}

/// 可重试的错误类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryableErrorType {
    /// 超时错误。
    Timeout,
    /// 连接/网络错误。
    ConnectionError,
    /// 临时性失败（如速率限制）。
    TemporaryFailure,
    /// 资源繁忙。
    ResourceBusy,
    /// 瞬态错误。
    TransientError,
}

/// 重试结果。
#[derive(Debug, Clone)]
pub struct RetryResult<T> {
    /// 最终结果值。
    pub value: T,
    /// 总尝试次数。
    pub attempts: usize,
    /// 总耗时。
    pub total_time: Duration,
    /// 是否使用了重试。
    pub retried: bool,
}

impl<T> RetryResult<T> {
    /// 创建新的重试结果。
    pub fn new(value: T, attempts: usize, total_time: Duration, retried: bool) -> Self {
        Self {
            value,
            attempts,
            total_time,
            retried,
        }
    }

    /// 创建不使用重试的结果。
    pub fn without_retry(value: T) -> Self {
        Self::new(value, 1, Duration::ZERO, false)
    }
}

/// 重试统计信息。
#[derive(Debug, Clone, Default)]
pub struct RetryStats {
    /// 所有操作的总重试次数。
    pub total_attempts: usize,
    /// 不使用重试的成功操作数。
    pub successes_without_retry: usize,
    /// 使用重试的成功操作数。
    pub successes_with_retry: usize,
    /// 重试耗尽后的失败操作数。
    pub failures: usize,
    /// 重试总耗时。
    pub total_retry_time: Duration,
}

impl RetryStats {
    /// 计算成功率（0.0-1.0）。
    pub fn success_rate(&self) -> f64 {
        let total = self.successes_without_retry + self.successes_with_retry + self.failures;
        if total == 0 {
            return 1.0;
        }
        (self.successes_without_retry + self.successes_with_retry) as f64 / total as f64
    }

    /// 计算重试率（0.0-1.0）。
    pub fn retry_rate(&self) -> f64 {
        let total = self.successes_without_retry + self.successes_with_retry + self.failures;
        if total == 0 {
            return 0.0;
        }
        self.successes_with_retry as f64 / total as f64
    }
}

/// 带 jitter 的退避延迟计算。
///
/// `base` 是指数退避计算出的基础延迟，`seed` 用于生成 ±25% 随机抖动，
/// 防止大量并发请求同时重试造成的惊群效应（thundering herd）。
fn delay_with_jitter(base: Duration, seed: u64) -> Duration {
    let base_ms = base.as_millis() as u64;
    // 基础延迟为零时无需计算比例，保持零等待并避免无意义的浮点运算。
    if base_ms == 0 {
        return base;
    }
    // seed % 50 ∈ [0,49]，+75 ∈ [75,124]，/100 ∈ [0.75, 1.24]
    let jitter_factor = ((seed % 50) + 75) as f64 / 100.0;
    let adjusted = base.as_millis() as f64 * jitter_factor;
    // 上限：base 的 2 倍，避免极端 jitter 翻倍延迟
    let cap = base.saturating_mul(2).as_millis() as u64;
    let millis = adjusted.round().max(1.0) as u64;
    Duration::from_millis(millis.min(cap))
}

/// 重试执行器。
///
/// 封装重试逻辑的执行器，管理重试配置和统计信息。
///
/// `execute()`/`execute_async()` 内部调用 `should_retry()` 做错误分类——
/// 永久错误（InvalidInput/NotFound/PermissionDenied/Cancelled/ExecutionFailed）
/// 立即返回失败，不重试不浪费资源；瞬态错误（TimedOut 等 config 中配置的
/// RetryableErrorType）在预算内按指数退避 + jitter 重试。
pub struct RetryExecutor {
    /// 重试配置。
    config: RetryConfig,
    /// 重试统计信息（线程安全）。
    stats: Arc<Mutex<RetryStats>>,
    /// 单调递增种子，用于 jitter 去相关。
    jitter_seed: Arc<std::sync::atomic::AtomicU64>,
}

impl RetryExecutor {
    /// 创建新的重试执行器。
    pub fn new(config: RetryConfig) -> Self {
        let mut config = config;
        config.max_attempts = config.max_attempts.max(1);
        Self {
            config,
            stats: Arc::new(Mutex::new(RetryStats::default())),
            jitter_seed: Arc::new(std::sync::atomic::AtomicU64::new(17)),
        }
    }

    /// 使用默认配置创建重试执行器。
    pub fn with_default_config() -> Self {
        Self::new(RetryConfig::default())
    }

    /// 获取重试统计信息。
    pub async fn stats(&self) -> RetryStats {
        self.stats.lock().await.clone()
    }

    /// 判断 AgentError 是否可重试。
    ///
    /// 仅瞬态错误（TimedOut，及 config 中的 TemporaryFailure/TransientError）
    /// 会重试；永久错误（InvalidInput/NotFound/PermissionDenied/Cancelled/
    /// ExecutionFailed）立即失败。
    pub fn is_retryable_error(&self, error: &AgentError) -> bool {
        // 先判断错误类别：永久错误立即结束，避免无效等待和重复执行副作用。
        match error {
            AgentError::TimedOut => self
                .config
                .retryable_errors
                .contains(&RetryableErrorType::Timeout),
            // ExecutionFailed 本质是永久错误（工具失败、权限不足等），
            // 默认 config 不含 TransientError → 默认不重试。
            // 如需重试需显式将 TransientError 加入 retryable_errors。
            AgentError::ExecutionFailed { .. } => self
                .config
                .retryable_errors
                .contains(&RetryableErrorType::TransientError),
            AgentError::InvalidInput { .. } => false,
            AgentError::NotFound { .. } => false,
            AgentError::PermissionDenied => false,
            AgentError::Cancelled => false,
            // 新增变体：状态机与预算错误均为永久错误，不重试
            AgentError::InvalidStateTransition { .. } => false,
            AgentError::BudgetExceeded { .. } => false,
        }
    }

    /// 获取下一次退避延迟（含 jitter）。
    fn next_delay(&self, attempt: usize) -> Duration {
        // 原子种子单调递增，使相邻重试获得不同抖动，降低并发同步重试概率。
        let seed = self
            .jitter_seed
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        delay_with_jitter(self.config.delay_for_attempt(attempt), seed)
    }

    /// 执行带重试逻辑的操作。
    ///
    /// # 参数
    /// - `operation`：每次调用都创建一个新的异步操作 future。
    ///
    /// # 返回值
    /// 成功时返回最终值及重试元数据；失败时返回操作错误。
    ///
    /// 错误分类由 `is_retryable_error()` 驱动：
    /// - 永久错误 → 立即返回失败（不重试、不耗资源）
    /// - 瞬态错误 → 指数退避 + jitter 重试，直到 max_attempts
    pub async fn execute<F, T, E>(&self, operation: F) -> Result<RetryResult<T>, E>
    where
        F: Fn() -> Pin<Box<dyn Future<Output = Result<T, E>> + Send>>,
        E: std::any::Any + std::error::Error + From<AgentError> + Clone + 'static,
    {
        let start = Instant::now();
        let mut attempts = 0;
        let max_attempts = self.config.max_attempts.max(1);

        loop {
            // attempts 从 1 开始计数，便于日志、统计与用户看到的尝试次数一致。
            attempts += 1;

            let result = operation().await;

            match result {
                // 成功时记录总尝试次数和耗时，并标记是否经历过退避重试。
                Ok(value) => {
                    let total_time = start.elapsed();
                    let retried = attempts > 1;

                    {
                        let mut stats = self.stats.lock().await;
                        stats.total_attempts += attempts;
                        if retried {
                            stats.successes_with_retry += 1;
                            stats.total_retry_time += total_time;
                        } else {
                            stats.successes_without_retry += 1;
                        }
                    }

                    tracing::debug!(
                        "{}",
                        t_with_params(
                            "agent.retry.operationSucceeded",
                            &[
                                ("attempts", &attempts.to_string()),
                                ("total_time", &format!("{:?}", total_time))
                            ]
                        )
                    );
                    return Ok(RetryResult::new(value, attempts, total_time, retried));
                }
                Err(error) => {
                    // 只有能向下转型为 AgentError 且分类允许的错误才进入重试路径。
                    let retryable = {
                        let any: &dyn std::any::Any = &error;
                        any.downcast_ref::<AgentError>()
                            .is_some_and(|e| self.is_retryable_error(e))
                    };

                    if !retryable {
                        // 不可重试错误立即计为失败并返回，绝不执行退避或第二次操作。
                        {
                            let mut stats = self.stats.lock().await;
                            stats.failures += 1;
                        }
                        tracing::warn!(
                            "{}",
                            t_with_params(
                                "agent.retry.nonRetryableError",
                                &[
                                    ("attempts", &attempts.to_string()),
                                    ("error", &format!("{:?}", error))
                                ]
                            )
                        );
                        return Err(error);
                    }

                    if attempts < max_attempts {
                        // 预算仍有剩余：计算抖动退避并异步等待，然后进入下一轮。
                        let delay = self.next_delay(attempts - 1);

                        tracing::warn!(
                            "{}",
                            t_with_params(
                                "agent.retry.transientRetry",
                                &[
                                    ("attempts", &attempts.to_string()),
                                    ("error", &error.to_string()),
                                    ("delay", &format!("{:?}", delay))
                                ]
                            )
                        );

                        sleep(delay).await;
                    } else {
                        // 最后一轮仍失败：记录耗尽预算，并返回最后一次错误。
                        {
                            let mut stats = self.stats.lock().await;
                            stats.total_attempts += attempts;
                            stats.failures += 1;
                        }
                        tracing::error!(
                            "{}",
                            t_with_params(
                                "agent.retry.operationFailedAfterAttempts",
                                &[
                                    ("attempts", &attempts.to_string()),
                                    ("error", &error.to_string())
                                ]
                            )
                        );
                        return Err(error);
                    }
                }
            }
        }
    }

    /// 执行带重试的异步操作。
    ///
    /// # 参数
    /// - `operation_factory`：每次尝试都重新创建 future 的异步操作工厂，避免复用已消费的 future。
    ///
    /// # 返回值
    /// 成功时返回包含值、尝试次数、耗时和重试标记的 `RetryResult`；
    /// 不可重试或重试耗尽时返回最后一次错误。
    ///
    /// 错误分类由 `is_retryable_error()` 驱动，与 `execute()` 一致。
    pub async fn execute_async<T, E, Fut>(
        &self,
        operation_factory: impl Fn() -> Fut,
    ) -> Result<RetryResult<T>, E>
    where
        Fut: Future<Output = Result<T, E>>,
        E: std::any::Any + std::error::Error + Clone + 'static,
    {
        let start = Instant::now();
        let mut attempts = 0;
        let max_attempts = self.config.max_attempts.max(1);

        loop {
            // attempts 从 1 开始计数，便于日志、统计与用户看到的尝试次数一致。
            attempts += 1;
            let result = operation_factory().await;

            match result {
                Ok(value) => {
                    let total_time = start.elapsed();
                    let retried = attempts > 1;
                    {
                        let mut stats = self.stats.lock().await;
                        stats.total_attempts += attempts;
                        if retried {
                            stats.successes_with_retry += 1;
                        } else {
                            stats.successes_without_retry += 1;
                        }
                    }
                    return Ok(RetryResult::new(value, attempts, total_time, retried));
                }
                Err(error) => {
                    // 只有能向下转型为 AgentError 且分类允许的错误才进入重试路径。
                    let retryable = {
                        let any: &dyn std::any::Any = &error;
                        any.downcast_ref::<AgentError>()
                            .is_some_and(|e| self.is_retryable_error(e))
                    };

                    if !retryable {
                        // 不可重试错误立即计为失败并返回，绝不执行退避或第二次操作。
                        {
                            let mut stats = self.stats.lock().await;
                            stats.failures += 1;
                        }
                        tracing::warn!(
                            "{}",
                            t_with_params(
                                "agent.retry.asyncNonRetryableError",
                                &[
                                    ("attempts", &attempts.to_string()),
                                    ("error", &format!("{:?}", error))
                                ]
                            )
                        );
                        return Err(error);
                    }

                    if attempts < max_attempts {
                        // 预算仍有剩余：计算抖动退避并异步等待，然后进入下一轮。
                        let delay = self.next_delay(attempts - 1);
                        tracing::warn!(
                            "{}",
                            t_with_params(
                                "agent.retry.asyncTransientRetry",
                                &[
                                    ("attempts", &attempts.to_string()),
                                    ("error", &error.to_string()),
                                    ("delay", &format!("{:?}", delay))
                                ]
                            )
                        );
                        sleep(delay).await;
                    } else {
                        // 最后一轮仍失败：记录耗尽预算，并返回最后一次错误。
                        {
                            let mut stats = self.stats.lock().await;
                            stats.total_attempts += attempts;
                            stats.failures += 1;
                        }
                        tracing::error!(
                            "{}",
                            t_with_params(
                                "agent.retry.asyncOperationFailedAfterAttempts",
                                &[
                                    ("attempts", &attempts.to_string()),
                                    ("error", &error.to_string())
                                ]
                            )
                        );
                        return Err(error);
                    }
                }
            }
        }
    }
}

impl Default for RetryExecutor {
    fn default() -> Self {
        Self::with_default_config()
    }
}

/// 重试配置构建器。
///
/// 用于流式构建 RetryConfig，提供链式调用接口。
pub struct RetryConfigBuilder {
    /// 内部配置对象。
    config: RetryConfig,
}

impl RetryConfigBuilder {
    /// 创建新的构建器实例。
    pub fn new() -> Self {
        Self {
            config: RetryConfig::default(),
        }
    }

    /// 设置最大重试次数。
    pub fn max_attempts(mut self, attempts: usize) -> Self {
        self.config.max_attempts = attempts.max(1);
        self
    }

    /// 设置初始延迟时间。
    pub fn initial_delay(mut self, delay: Duration) -> Self {
        self.config.initial_delay = delay;
        self
    }

    /// 设置最大延迟时间。
    pub fn max_delay(mut self, delay: Duration) -> Self {
        self.config.max_delay = delay;
        self
    }

    /// 设置指数退避乘数。
    pub fn exponential_backoff(mut self, multiplier: f64) -> Self {
        self.config.backoff_multiplier = multiplier;
        self
    }

    /// 设置是否对超时错误进行重试。
    pub fn retry_on_timeout(mut self, retry: bool) -> Self {
        if retry
            && !self
                .config
                .retryable_errors
                .contains(&RetryableErrorType::Timeout)
        {
            self.config
                .retryable_errors
                .push(RetryableErrorType::Timeout);
        } else if !retry {
            self.config
                .retryable_errors
                .retain(|e| *e != RetryableErrorType::Timeout);
        }
        self
    }

    /// 设置是否对连接错误进行重试。
    pub fn retry_on_connection_error(mut self, retry: bool) -> Self {
        if retry
            && !self
                .config
                .retryable_errors
                .contains(&RetryableErrorType::ConnectionError)
        {
            self.config
                .retryable_errors
                .push(RetryableErrorType::ConnectionError);
        } else if !retry {
            self.config
                .retryable_errors
                .retain(|e| *e != RetryableErrorType::ConnectionError);
        }
        self
    }

    /// 构建最终的 RetryConfig。
    pub fn build(self) -> RetryConfig {
        self.config
    }
}

impl Default for RetryConfigBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    #[test]
    fn test_retry_config_default() {
        let config = RetryConfig::default();
        assert_eq!(config.max_attempts, 3);
        assert_eq!(config.initial_delay, Duration::from_millis(100));
        assert_eq!(config.max_delay, Duration::from_secs(10));
        assert_eq!(config.backoff_multiplier, 2.0);
    }

    #[test]
    fn test_retry_config_builder() {
        let config = RetryConfigBuilder::new()
            .max_attempts(5)
            .initial_delay(Duration::from_millis(200))
            .max_delay(Duration::from_secs(30))
            .exponential_backoff(1.5)
            .retry_on_timeout(true)
            .build();

        assert_eq!(config.max_attempts, 5);
        assert_eq!(config.initial_delay, Duration::from_millis(200));
        assert_eq!(config.max_delay, Duration::from_secs(30));
        assert_eq!(config.backoff_multiplier, 1.5);
        assert!(
            config
                .retryable_errors
                .contains(&RetryableErrorType::Timeout)
        );
    }

    #[test]
    fn test_delay_calculation() {
        let config = RetryConfig::default();

        assert_eq!(config.delay_for_attempt(0), Duration::from_millis(100));
        assert_eq!(config.delay_for_attempt(1), Duration::from_millis(200));
        assert_eq!(config.delay_for_attempt(2), Duration::from_millis(400));
        assert_eq!(config.delay_for_attempt(100), config.max_delay);
    }

    #[test]
    fn test_retry_result() {
        let result = RetryResult::new(42, 3, Duration::from_secs(1), true);
        assert_eq!(result.value, 42);
        assert_eq!(result.attempts, 3);
        assert!(result.retried);

        let result = RetryResult::without_retry(42);
        assert_eq!(result.attempts, 1);
        assert!(!result.retried);
    }

    #[test]
    fn test_retry_stats() {
        let stats = RetryStats {
            total_attempts: 10,
            successes_without_retry: 5,
            successes_with_retry: 3,
            failures: 2,
            total_retry_time: Duration::from_secs(5),
        };
        assert_eq!(stats.success_rate(), 0.8);
        assert_eq!(stats.retry_rate(), 0.3);
    }

    #[tokio::test]
    async fn test_retry_executor_stats() {
        let executor = RetryExecutor::with_default_config();
        let stats = executor.stats().await;

        assert_eq!(stats.total_attempts, 0);
        assert_eq!(stats.successes_without_retry, 0);
        assert_eq!(stats.successes_with_retry, 0);
        assert_eq!(stats.failures, 0);
    }

    #[test]
    fn test_retryable_error_types() {
        assert_ne!(
            RetryableErrorType::Timeout,
            RetryableErrorType::ConnectionError
        );
        assert_ne!(
            RetryableErrorType::TemporaryFailure,
            RetryableErrorType::ResourceBusy
        );
    }

    // ── 集成：should_retry 错误分类 ───────────────

    #[test]
    fn test_should_retry_timeout() {
        let executor = RetryExecutor::with_default_config();
        assert!(executor.is_retryable_error(&AgentError::TimedOut));
    }

    #[test]
    fn test_should_not_retry_permanent_errors() {
        let executor = RetryExecutor::with_default_config();
        assert!(!executor.is_retryable_error(&AgentError::InvalidInput {
            reason: "bad".into(),
        }));
        assert!(!executor.is_retryable_error(&AgentError::NotFound { id: "x".into() }));
        assert!(!executor.is_retryable_error(&AgentError::PermissionDenied));
        assert!(!executor.is_retryable_error(&AgentError::Cancelled));
        assert!(!executor.is_retryable_error(&AgentError::ExecutionFailed {
            reason: "broken".into(),
        }));
    }

    // ── 集成：execute() ───────────────────────────────────────

    #[tokio::test]
    async fn execute_retries_transient_then_succeeds() {
        let executor = RetryExecutor::with_default_config();
        let attempt = Arc::new(AtomicU64::new(0));
        let a = Arc::clone(&attempt);
        let result: Result<RetryResult<u64>, AgentError> = executor
            .execute(|| {
                let a = Arc::clone(&a);
                Box::pin(async move {
                    let n = a.fetch_add(1, Ordering::SeqCst);
                    if n < 2 {
                        Err(AgentError::TimedOut)
                    } else {
                        Ok(42u64)
                    }
                })
            })
            .await;
        assert!(result.is_ok());
        let rr = result.unwrap();
        assert_eq!(rr.value, 42);
        assert_eq!(rr.attempts, 3);
        assert!(rr.retried);
    }

    #[tokio::test]
    async fn execute_fails_fast_on_permanent_error() {
        let executor = RetryExecutor::with_default_config();
        let result: Result<RetryResult<u64>, AgentError> = executor
            .execute(|| Box::pin(async move { Err(AgentError::Cancelled) }))
            .await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, AgentError::Cancelled));
        let stats = executor.stats().await;
        assert_eq!(stats.failures, 1);
        assert_eq!(stats.successes_without_retry, 0);
        assert_eq!(stats.successes_with_retry, 0);
    }

    #[tokio::test]
    async fn execute_exhausts_transient_retries() {
        let config = RetryConfig::default().with_max_attempts(3);
        let executor = RetryExecutor::new(config);
        let result: Result<RetryResult<u64>, AgentError> = executor
            .execute(|| Box::pin(async move { Err(AgentError::TimedOut) }))
            .await;
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), AgentError::TimedOut));
    }

    #[tokio::test]
    async fn zero_attempt_config_is_clamped_at_execution_boundary() {
        let mut config = RetryConfig::default();
        config.max_attempts = 0;
        let executor = RetryExecutor::new(config);
        let calls = Arc::new(AtomicU64::new(0));
        let sync_calls = Arc::clone(&calls);
        let result: Result<RetryResult<u64>, AgentError> = executor
            .execute(|| {
                let calls = Arc::clone(&sync_calls);
                Box::pin(async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err(AgentError::TimedOut)
                })
            })
            .await;
        assert!(matches!(result, Err(AgentError::TimedOut)));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let async_calls = Arc::new(AtomicU64::new(0));
        let async_calls_for_operation = Arc::clone(&async_calls);
        let result: Result<RetryResult<u64>, AgentError> = executor
            .execute_async(|| {
                let calls = Arc::clone(&async_calls_for_operation);
                async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    Err(AgentError::TimedOut)
                }
            })
            .await;
        assert!(matches!(result, Err(AgentError::TimedOut)));
        assert_eq!(async_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn execute_success_first_attempt() {
        let executor = RetryExecutor::with_default_config();
        let result: Result<RetryResult<u64>, AgentError> = executor
            .execute(|| Box::pin(async move { Ok(123u64) }))
            .await;
        let rr = result.unwrap();
        assert_eq!(rr.value, 123);
        assert!(!rr.retried);
    }

    // ── 集成：execute_async() ─────────────────────────────────

    #[tokio::test]
    async fn execute_async_retries_transient() {
        let executor = RetryExecutor::with_default_config();
        let attempt = Arc::new(AtomicU64::new(0));
        let a = Arc::clone(&attempt);
        let result: Result<RetryResult<u64>, AgentError> = executor
            .execute_async(|| {
                let a = Arc::clone(&a);
                async move {
                    let n = a.fetch_add(1, Ordering::SeqCst);
                    if n < 1 {
                        Err(AgentError::TimedOut)
                    } else {
                        Ok(99u64)
                    }
                }
            })
            .await;
        assert_eq!(result.unwrap().value, 99);
    }

    #[tokio::test]
    async fn execute_async_fails_fast_on_cancelled() {
        let executor = RetryExecutor::with_default_config();
        let result: Result<RetryResult<u64>, AgentError> = executor
            .execute_async(|| async { Err(AgentError::Cancelled) })
            .await;
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), AgentError::Cancelled));
    }

    // ── 抖动边界 ────────────────────────────────────────────────

    #[test]
    fn jitter_is_bounded_within_multiplier_of_base() {
        let base = Duration::from_millis(1000);
        let mut min = u64::MAX;
        let mut max = 0u64;
        for i in 0..100 {
            let j = delay_with_jitter(base, i);
            min = min.min(j.as_millis() as u64);
            max = max.max(j.as_millis() as u64);
        }
        // 抖动系数 0.75..1.24 → [750, 1240]
        assert!(min >= 750, "jitter min={min} below 75% of base");
        assert!(max <= 2000, "jitter max={max} above 2x cap");
    }

    #[test]
    fn jitter_zero_base_returns_zero() {
        assert_eq!(delay_with_jitter(Duration::ZERO, 42), Duration::ZERO);
    }
}
