//! 可靠性策略与熔断器。
//!
//! 本模块提供独立于具体 provider 的错误分类、重试策略和 circuit breaker 状态机。
//! 它负责决定“是否继续尝试”和“何时恢复探测”，不负责发起具体网络请求。
use crate::ApiError;
use poem_i18n::t_with_params;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 错误的可靠性分类，用于决定是否允许再次尝试。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    /// 短暂的服务端或网络故障。
    Transient,
    /// 服务端限流，可依据 retry-after 延迟。
    RateLimited,
    /// 请求超时，可重试但需遵守上层预算。
    Timeout,
    /// 参数、解析等永久性错误。
    Permanent,
    /// 调用方主动取消，不应再次发送。
    Cancelled,
}

impl ErrorClass {
    /// 判断该类别是否允许重试。
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::Transient | Self::RateLimited | Self::Timeout)
    }
}

/// 将错误映射为可靠性类别，并可提供服务端建议的等待时间。
pub trait ClassifyError {
    fn error_class(&self) -> ErrorClass;

    fn retry_after(&self) -> Option<Duration> {
        None
    }
}

impl ClassifyError for ApiError {
    fn error_class(&self) -> ErrorClass {
        match self {
            ApiError::Http { reason }
                if ![
                    "HTTP 400", "HTTP 401", "HTTP 403", "HTTP 404", "HTTP 405", "HTTP 406",
                    "HTTP 409", "HTTP 415", "HTTP 422",
                ]
                .iter()
                .any(|status| reason.contains(status)) =>
            {
                ErrorClass::Transient
            }
            ApiError::Http { .. } => ErrorClass::Permanent,
            ApiError::ProviderUnavailable { .. } => ErrorClass::Transient,
            ApiError::TimedOut { .. } => ErrorClass::Timeout,
            ApiError::RateLimit { .. } => ErrorClass::RateLimited,
            ApiError::Cancelled => ErrorClass::Cancelled,
            ApiError::InvalidRequest { .. }
            | ApiError::PromptTooLong { .. }
            | ApiError::MaxOutputTokens { .. }
            | ApiError::FallbackTriggered { .. }
            | ApiError::Parse { .. } => ErrorClass::Permanent,
        }
    }

    fn retry_after(&self) -> Option<Duration> {
        match self {
            ApiError::RateLimit {
                retry_after_seconds: Some(seconds),
                ..
            } => Some(Duration::from_secs(*seconds)),
            _ => None,
        }
    }
}

/// 指数退避的抖动策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JitterStrategy {
    None,
    Full,
}

/// 通用重试策略参数。
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// 最大尝试次数，包含首次调用。
    pub max_attempts: u32,
    /// 首次失败后的基础等待时间。
    pub initial_backoff: Duration,
    /// 单次等待的上限。
    pub max_backoff: Duration,
    /// 每次失败的退避倍数。
    pub multiplier: f64,
    /// 是否为等待时间加入抖动。
    pub jitter: JitterStrategy,
}

impl RetryPolicy {
    pub fn validate(&self) -> Result<(), String> {
        if self.max_attempts == 0 {
            return Err("retry max_attempts must be at least one".to_string());
        }
        if self.initial_backoff.is_zero() {
            return Err("retry initial_backoff must be non-zero".to_string());
        }
        if self.max_backoff < self.initial_backoff {
            return Err("retry max_backoff must not be below initial_backoff".to_string());
        }
        if !self.multiplier.is_finite() || self.multiplier < 1.0 {
            return Err("retry multiplier must be finite and at least one".to_string());
        }
        Ok(())
    }

    pub fn delay_for(&self, retry_index: u32, entropy: u64) -> Duration {
        let exponent = retry_index.saturating_sub(1) as i32;
        let capped = Duration::from_secs_f64(
            (self.initial_backoff.as_secs_f64() * self.multiplier.powi(exponent))
                .min(self.max_backoff.as_secs_f64()),
        );
        match self.jitter {
            JitterStrategy::None => capped,
            JitterStrategy::Full => {
                let fraction = entropy as f64 / u64::MAX as f64;
                Duration::from_secs_f64(capped.as_secs_f64() * fraction)
            }
        }
    }

    pub fn execute<T, E, F>(&self, operation: F) -> Result<T, E>
    where
        E: ClassifyError,
        F: FnMut(u32) -> Result<T, E>,
    {
        self.execute_with(operation, std::thread::sleep, next_entropy)
    }

    pub fn execute_with<T, E, F, S, R>(
        &self,
        mut operation: F,
        mut sleep: S,
        mut entropy: R,
    ) -> Result<T, E>
    where
        E: ClassifyError,
        F: FnMut(u32) -> Result<T, E>,
        S: FnMut(Duration),
        R: FnMut() -> u64,
    {
        if self.max_attempts == 0 {
            tracing::warn!(
                "RetryPolicy.execute_with: zero max_attempts, returning operation error directly"
            );
            return operation(0);
        }
        // 运行时校验 RetryPolicy 参数合法性（debug_assert! 在 release 构建中被剥离，
        // 因此用显式的 tracing + 早退保证校验始终生效）。
        if let Err(err) = self.validate() {
            tracing::error!(
                "{}",
                t_with_params("api.retryPolicyInvalidSkipRetry", &[("error", &err)])
            );
            return operation(0);
        }
        for attempt in 1..=self.max_attempts {
            match operation(attempt) {
                Ok(value) => return Ok(value),
                Err(error) => {
                    if attempt == self.max_attempts || !error.error_class().is_retryable() {
                        return Err(error);
                    }
                    let delay = error
                        .retry_after()
                        .unwrap_or_else(|| self.delay_for(attempt, entropy()));
                    sleep(delay);
                }
            }
        }
        tracing::debug!(
            "RetryPolicy.execute_with: all {max_attempts} attempts exhausted",
            max_attempts = self.max_attempts
        );
        // 该兜底路径只在循环没有返回结果时到达；正常配置下循环会在成功、永久错误或耗尽时返回。
        operation(0)
    }
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 4,
            initial_backoff: Duration::from_millis(250),
            max_backoff: Duration::from_secs(30),
            multiplier: 2.0,
            jitter: JitterStrategy::Full,
        }
    }
}

fn next_entropy() -> u64 {
    static STATE: AtomicU64 = AtomicU64::new(0);
    let seed = STATE.load(Ordering::Relaxed);
    if seed == 0 {
        let initial = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64
            ^ std::process::id() as u64;
        let _ = STATE.compare_exchange(0, initial.max(1), Ordering::Relaxed, Ordering::Relaxed);
    }
    let mut current = STATE.load(Ordering::Relaxed);
    loop {
        let mut next = current;
        next ^= next << 13;
        next ^= next >> 7;
        next ^= next << 17;
        match STATE.compare_exchange(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(observed) => current = observed,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CircuitBreakerConfig {
    /// 统计最近结果的滑动窗口大小。
    pub window_size: usize,
    /// 窗口内允许触发熔断的失败数量。
    pub failure_threshold: usize,
    /// 熔断保持 Open 的时间，期满后进入 HalfOpen 探测。
    pub open_duration: Duration,
    /// HalfOpen 状态允许同时进行的探测调用数。
    pub half_open_max_calls: usize,
    /// HalfOpen 状态成功多少次后恢复 Closed。
    pub half_open_success_threshold: usize,
}

impl CircuitBreakerConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.window_size == 0 || self.failure_threshold == 0 {
            return Err("circuit window and failure threshold must be non-zero".to_string());
        }
        if self.failure_threshold > self.window_size {
            return Err("circuit failure threshold exceeds window size".to_string());
        }
        if self.open_duration.is_zero()
            || self.half_open_max_calls == 0
            || self.half_open_success_threshold == 0
            || self.half_open_success_threshold > self.half_open_max_calls
        {
            return Err("invalid circuit open or half-open configuration".to_string());
        }
        Ok(())
    }
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            window_size: 20,
            failure_threshold: 10,
            open_duration: Duration::from_secs(30),
            half_open_max_calls: 3,
            half_open_success_threshold: 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    /// 正常放行请求，并持续记录结果。
    Closed,
    /// 暂停请求，等待 Open 持续时间结束。
    Open,
    /// 放行有限探测调用，依据结果决定恢复或再次熔断。
    HalfOpen,
}

#[derive(Debug)]
enum InternalCircuitState {
    Closed,
    Open { until: Instant },
    HalfOpen { in_flight: usize, successes: usize },
}

#[derive(Debug)]
struct CircuitInner {
    state: InternalCircuitState,
    outcomes: VecDeque<bool>,
}

#[derive(Debug)]
pub struct CircuitBreaker {
    /// 熔断阈值和 HalfOpen 探测参数。
    config: CircuitBreakerConfig,
    /// 受互斥锁保护的状态与滑动窗口结果。
    inner: Mutex<CircuitInner>,
}

impl CircuitBreaker {
    pub fn new(config: CircuitBreakerConfig) -> Result<Self, String> {
        // 构造时拒绝非法阈值，避免运行中出现无法恢复的状态机配置。
        config.validate()?;
        Ok(Self {
            config,
            inner: Mutex::new(CircuitInner {
                state: InternalCircuitState::Closed,
                outcomes: VecDeque::new(),
            }),
        })
    }

    pub fn state(&self) -> CircuitState {
        self.state_at(Instant::now())
    }

    pub fn state_at(&self, now: Instant) -> CircuitState {
        let mut inner = self.lock_inner();
        Self::transition_open_to_half_open(&mut inner, now);
        match inner.state {
            InternalCircuitState::Closed => CircuitState::Closed,
            InternalCircuitState::Open { .. } => CircuitState::Open,
            InternalCircuitState::HalfOpen { .. } => CircuitState::HalfOpen,
        }
    }

    pub fn allow_call(&self) -> bool {
        self.allow_call_at(Instant::now())
    }

    pub fn allow_call_at(&self, now: Instant) -> bool {
        let mut inner = self.lock_inner();
        // 先处理 Open 到期转换，再决定当前调用是否占用 HalfOpen 配额。
        Self::transition_open_to_half_open(&mut inner, now);
        match &mut inner.state {
            InternalCircuitState::Closed => true,
            InternalCircuitState::Open { .. } => {
                // Open 状态在冷却期内拒绝调用，不消耗任何探测配额。
                false
            }
            InternalCircuitState::HalfOpen { in_flight, .. } => {
                if *in_flight >= self.config.half_open_max_calls {
                    // HalfOpen 只允许有限并发探测，超出部分等待后续调用。
                    false
                } else {
                    *in_flight += 1;
                    true
                }
            }
        }
    }

    pub fn record_success(&self) {
        self.record_success_at(Instant::now());
    }

    pub fn record_success_at(&self, _now: Instant) {
        let mut inner = self.lock_inner();
        match &mut inner.state {
            InternalCircuitState::Closed => self.push_outcome(&mut inner, true),
            InternalCircuitState::HalfOpen {
                in_flight,
                successes,
            } => {
                // 每次探测完成都释放占用；达到成功阈值后清空历史并恢复 Closed。
                *in_flight = in_flight.saturating_sub(1);
                *successes += 1;
                *successes += 1;
                if *successes >= self.config.half_open_success_threshold {
                    inner.state = InternalCircuitState::Closed;
                    inner.outcomes.clear();
                }
            }
            InternalCircuitState::Open { .. } => {}
        }
    }

    pub fn record_failure(&self) {
        self.record_failure_at(Instant::now());
    }

    pub fn record_failure_at(&self, now: Instant) {
        let mut inner = self.lock_inner();
        match inner.state {
            InternalCircuitState::HalfOpen { .. } => {
                // 探测失败立即重新打开熔断器，并重新开始冷却计时。
                inner.state = InternalCircuitState::Open {
                    until: now + self.config.open_duration,
                };
            }
            InternalCircuitState::Closed => {
                // Closed 状态把本次失败加入滑动窗口，仅在窗口内失败数达阈值时熔断。
                self.push_outcome(&mut inner, false);
                let failures = inner.outcomes.iter().filter(|success| !**success).count();
                if failures >= self.config.failure_threshold {
                    inner.state = InternalCircuitState::Open {
                        until: now + self.config.open_duration,
                    };
                }
            }
            InternalCircuitState::Open { .. } => {}
        }
    }

    fn lock_inner(&self) -> MutexGuard<'_, CircuitInner> {
        self.inner.lock().unwrap_or_else(|poisoned| {
            tracing::error!("circuit breaker mutex was poisoned; recovering contained state");
            poisoned.into_inner()
        })
    }

    pub fn execute<T, E, F>(&self, operation: F) -> Result<T, CircuitError<E>>
    where
        F: FnOnce() -> Result<T, E>,
    {
        // 先占用熔断器许可；Open 或 HalfOpen 配额耗尽时不执行副作用操作。
        if !self.allow_call() {
            return Err(CircuitError::Open);
        }
        match operation() {
            Ok(value) => {
                self.record_success();
                Ok(value)
            }
            Err(error) => {
                self.record_failure();
                Err(CircuitError::Operation(error))
            }
        }
    }

    fn transition_open_to_half_open(inner: &mut CircuitInner, now: Instant) {
        if matches!(inner.state, InternalCircuitState::Open { until } if now >= until) {
            inner.state = InternalCircuitState::HalfOpen {
                in_flight: 0,
                successes: 0,
            };
        }
    }

    fn push_outcome(&self, inner: &mut CircuitInner, success: bool) {
        inner.outcomes.push_back(success);
        while inner.outcomes.len() > self.config.window_size {
            inner.outcomes.pop_front();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CircuitError<E> {
    /// 熔断器拒绝执行，调用方应等待冷却或走降级路径。
    Open,
    /// 熔断器允许执行，但底层操作返回了原始错误。
    Operation(E),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_not_found_is_permanent() {
        let error = ApiError::Http {
            reason: "HTTP 404: model_not_found".to_string(),
        };
        assert_eq!(error.error_class(), ErrorClass::Permanent);
        assert!(!error.error_class().is_retryable());
    }

    #[test]
    fn full_jitter_stays_between_zero_and_exponential_cap() {
        let policy = RetryPolicy {
            max_attempts: 4,
            initial_backoff: Duration::from_secs(1),
            max_backoff: Duration::from_secs(10),
            multiplier: 2.0,
            jitter: JitterStrategy::Full,
        };
        assert_eq!(policy.delay_for(1, 0), Duration::ZERO);
        assert!(policy.delay_for(3, u64::MAX) <= Duration::from_secs(4));
    }

    #[test]
    fn retry_classification_stops_permanent_errors_without_sleep() {
        let policy = RetryPolicy::default();
        let mut sleeps = Vec::new();
        let result = policy.execute_with(
            |_| -> Result<(), ApiError> {
                Err(ApiError::InvalidRequest {
                    reason: "bad request".to_string(),
                })
            },
            |delay| sleeps.push(delay),
            || 0,
        );
        assert!(matches!(result, Err(ApiError::InvalidRequest { .. })));
        assert!(sleeps.is_empty());
    }

    #[test]
    fn rate_limit_retry_after_overrides_jitter() {
        let policy = RetryPolicy {
            max_attempts: 2,
            ..RetryPolicy::default()
        };
        let mut calls = 0;
        let mut sleeps = Vec::new();
        let result = policy.execute_with(
            |_| {
                calls += 1;
                if calls == 1 {
                    Err(ApiError::RateLimit {
                        reason: "slow down".to_string(),
                        retry_after_seconds: Some(7),
                    })
                } else {
                    Ok("ok")
                }
            },
            |delay| sleeps.push(delay),
            || 0,
        );
        assert_eq!(result.unwrap(), "ok");
        assert_eq!(sleeps, vec![Duration::from_secs(7)]);
    }

    #[test]
    fn sliding_window_opens_then_half_opens_and_closes() {
        let config = CircuitBreakerConfig {
            window_size: 4,
            failure_threshold: 3,
            open_duration: Duration::from_secs(10),
            half_open_max_calls: 2,
            half_open_success_threshold: 2,
        };
        let breaker = CircuitBreaker::new(config).unwrap();
        let now = Instant::now();
        breaker.record_failure_at(now);
        breaker.record_failure_at(now);
        breaker.record_success_at(now);
        breaker.record_failure_at(now);
        assert_eq!(breaker.state_at(now), CircuitState::Open);
        assert!(!breaker.allow_call_at(now));

        let later = now + Duration::from_secs(11);
        assert!(breaker.allow_call_at(later));
        assert_eq!(breaker.state_at(later), CircuitState::HalfOpen);
        breaker.record_success_at(later);
        assert!(breaker.allow_call_at(later));
        breaker.record_success_at(later);
        assert_eq!(breaker.state_at(later), CircuitState::Closed);
    }

    #[test]
    fn circuit_breaker_recovers_after_mutex_poison_without_process_panic() {
        let breaker = CircuitBreaker::new(CircuitBreakerConfig::default()).unwrap();
        let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = breaker.inner.lock().unwrap();
            panic!("poison circuit breaker for recovery test");
        }));
        assert!(poisoned.is_err());

        assert_eq!(breaker.state(), CircuitState::Closed);
        assert!(breaker.allow_call());
        breaker.record_failure();
        breaker.record_success();
        assert_eq!(breaker.state(), CircuitState::Closed);
    }
}
