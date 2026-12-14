//! 限流器算法。
//!
//! 令牌桶和滑动窗口实现。

use crate::error::RateLimitResult;
use async_trait::async_trait;
use std::collections::VecDeque;
use std::time::Instant;
use tokio::sync::RwLock;

/// 限流器算法 trait。
#[async_trait]
pub trait RateLimiter: Send + Sync {
    /// 检查请求是否被允许。
    async fn check(&self, key: &str) -> RateLimitResult<bool>;

    /// 获取指定 key 的当前限流状态。
    async fn status(&self, key: &str) -> RateLimitStatus;

    /// 获取限流器名称。
    fn name(&self) -> &str;
}

/// 限流状态。
#[derive(Debug, Clone)]
pub struct RateLimitStatus {
    /// 请求是否被允许。
    pub allowed: bool,
    /// 剩余令牌/请求数。
    pub remaining: u64,
    /// 总限制。
    pub limit: u64,
    /// 距离重置的秒数。
    pub reset_in: u64,
}

/// Token bucket algorithm.
///
/// 经典令牌桶限流器。令牌按固定速率添加并由请求消耗；没有可用令牌时拒绝请求。
pub struct TokenBucket {
    /// 按 key 分桶。
    buckets: RwLock<std::collections::HashMap<String, TokenBucketState>>,
    /// 最大令牌数（突发容量）。
    max_tokens: u64,
    /// 每秒添加的令牌数。
    refill_rate: f64,
}

struct TokenBucketState {
    tokens: f64,
    last_refill: Instant,
    limit: u64,
}

impl TokenBucket {
    /// 创建新的令牌桶。
    ///
    /// - `max_tokens`：最大令牌数（突发容量）
    /// - `refill_rate`：每秒添加的令牌数
    pub fn new(max_tokens: u64, refill_rate: u64) -> Self {
        Self {
            buckets: RwLock::new(std::collections::HashMap::new()),
            max_tokens,
            refill_rate: refill_rate as f64,
        }
    }

    /// 创建每秒令牌桶。
    pub fn per_second(max_tokens: u64, refills_per_second: u64) -> Self {
        Self {
            buckets: RwLock::new(std::collections::HashMap::new()),
            max_tokens,
            refill_rate: refills_per_second as f64,
        }
    }

    /// 为桶补充令牌。
    fn refill(&self, state: &mut TokenBucketState) {
        let now = Instant::now();
        let elapsed_seconds = now.duration_since(state.last_refill).as_secs_f64();
        state.tokens =
            (state.tokens + elapsed_seconds * self.refill_rate).min(self.max_tokens as f64);
        state.last_refill = now;
    }
}

#[async_trait]
impl RateLimiter for TokenBucket {
    async fn check(&self, key: &str) -> RateLimitResult<bool> {
        let mut buckets = self.buckets.write().await;
        let state = buckets.entry(key.to_string()).or_insert_with(|| {
            let now = Instant::now();
            TokenBucketState {
                tokens: self.max_tokens as f64,
                last_refill: now,
                limit: self.max_tokens,
            }
        });

        // Refill tokens
        self.refill(state);

        // 检查请求是否被允许
        if state.tokens >= 1.0 {
            state.tokens -= 1.0;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn status(&self, key: &str) -> RateLimitStatus {
        let mut buckets = self.buckets.write().await;
        let state = buckets.get_mut(key);

        match state {
            Some(state) => {
                self.refill(state);
                let reset_in = if state.tokens >= self.max_tokens as f64 {
                    0
                } else if self.refill_rate == 0.0 {
                    u64::MAX
                } else {
                    ((self.max_tokens as f64 - state.tokens) / self.refill_rate).ceil() as u64
                };
                RateLimitStatus {
                    allowed: state.tokens >= 1.0,
                    remaining: state.tokens as u64,
                    limit: state.limit,
                    reset_in,
                }
            }
            None => RateLimitStatus {
                allowed: true,
                remaining: self.max_tokens,
                limit: self.max_tokens,
                reset_in: 0,
            },
        }
    }

    fn name(&self) -> &str {
        "token_bucket"
    }
}

/// 滑动窗口限流器。
///
/// 使用滑动窗口统计最近 N 秒内的请求数。
pub struct SlidingWindow {
    /// 按 key 分窗口。
    windows: RwLock<std::collections::HashMap<String, VecDeque<(Instant, u64)>>>,
    /// 窗口大小（秒）。
    window_size: u64,
    /// 每窗口最大请求数。
    max_requests: u64,
}

impl SlidingWindow {
    /// 创建新的滑动窗口限流器。
    pub fn new(window_size: u64, max_requests: u64) -> Self {
        Self {
            windows: RwLock::new(std::collections::HashMap::new()),
            window_size,
            max_requests,
        }
    }

    /// 创建每分钟限流器。
    pub fn per_minute(max_requests: u64) -> Self {
        Self::new(60, max_requests)
    }

    /// 创建每小时限流器。
    pub fn per_hour(max_requests: u64) -> Self {
        Self::new(3600, max_requests)
    }
}

#[async_trait]
impl RateLimiter for SlidingWindow {
    async fn check(&self, key: &str) -> RateLimitResult<bool> {
        let mut windows = self.windows.write().await;
        let window = windows.entry(key.to_string()).or_insert_with(VecDeque::new);
        let now = Instant::now();

        // Remove expired entries
        let cutoff = now - std::time::Duration::from_secs(self.window_size);
        while let Some(front) = window.front() {
            if front.0 < cutoff {
                window.pop_front();
            } else {
                break;
            }
        }

        // Check count
        let count: u64 = window.iter().map(|(_, c)| c).sum();
        if count >= self.max_requests {
            return Ok(false);
        }

        // Add request
        window.push_back((now, 1));
        Ok(true)
    }

    async fn status(&self, key: &str) -> RateLimitStatus {
        let windows = self.windows.read().await;
        let window = windows.get(key);

        match window {
            Some(window) => {
                let count: u64 = window.iter().map(|(_, c)| c).sum();
                let oldest = window.front().map(|(t, _)| *t).unwrap_or(Instant::now());
                let reset_in = (std::time::Duration::from_secs(self.window_size)
                    - oldest.elapsed())
                .as_secs()
                .min(self.window_size);

                RateLimitStatus {
                    allowed: count < self.max_requests,
                    remaining: self.max_requests.saturating_sub(count),
                    limit: self.max_requests,
                    reset_in,
                }
            }
            None => RateLimitStatus {
                allowed: true,
                remaining: self.max_requests,
                limit: self.max_requests,
                reset_in: 0,
            },
        }
    }

    fn name(&self) -> &str {
        "sliding_window"
    }
}

/// 多层级限流器。
///
/// 组合多个限流器。请求必须通过所有限流器才能被允许。
pub struct MultiTierLimiter {
    limiters: Vec<Box<dyn RateLimiter>>,
}

impl MultiTierLimiter {
    pub fn new() -> Self {
        Self {
            limiters: Vec::new(),
        }
    }

    pub fn add<L: RateLimiter + 'static>(mut self, limiter: L) -> Self {
        self.limiters.push(Box::new(limiter));
        self
    }
}

impl Default for MultiTierLimiter {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl RateLimiter for MultiTierLimiter {
    async fn check(&self, key: &str) -> RateLimitResult<bool> {
        for limiter in &self.limiters {
            if !limiter.check(key).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn status(&self, key: &str) -> RateLimitStatus {
        // 返回最严格的状态
        let mut strictest = RateLimitStatus {
            allowed: true,
            remaining: u64::MAX,
            limit: u64::MAX,
            reset_in: 0,
        };

        for limiter in &self.limiters {
            let status = limiter.status(key).await;
            if status.remaining < strictest.remaining {
                strictest = status;
            }
        }

        strictest
    }

    fn name(&self) -> &str {
        "multi_tier"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_token_bucket() {
        let limiter = TokenBucket::new(5, 10);

        // Should allow 5 requests
        for _ in 0..5 {
            assert!(limiter.check("key").await.unwrap());
        }

        // 6th should be denied
        assert!(!limiter.check("key").await.unwrap());
    }

    #[tokio::test]
    async fn test_sliding_window() {
        let limiter = SlidingWindow::new(10, 3);

        assert!(limiter.check("key").await.unwrap());
        assert!(limiter.check("key").await.unwrap());
        assert!(limiter.check("key").await.unwrap());
        assert!(!limiter.check("key").await.unwrap());
    }

    #[tokio::test]
    async fn test_status() {
        let limiter = TokenBucket::new(5, 10);

        let status = limiter.status("no-key").await;
        assert_eq!(status.remaining, 5);

        limiter.check("key").await.unwrap();
        let status = limiter.status("key").await;
        assert_eq!(status.remaining, 4);
    }

    #[tokio::test]
    async fn token_bucket_honors_low_refill_rate() {
        let limiter = TokenBucket::new(1, 1);
        assert!(limiter.check("key").await.unwrap());
        assert!(!limiter.check("key").await.unwrap());

        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        assert!(!limiter.check("key").await.unwrap());
        tokio::time::sleep(std::time::Duration::from_millis(900)).await;
        assert!(limiter.check("key").await.unwrap());
    }

    #[tokio::test]
    async fn token_bucket_status_refills_elapsed_time() {
        let limiter = TokenBucket::new(1, 10);
        assert!(limiter.check("key").await.unwrap());
        tokio::time::sleep(std::time::Duration::from_millis(120)).await;

        let status = limiter.status("key").await;
        assert!(status.allowed);
        assert_eq!(status.remaining, 1);
        assert_eq!(status.reset_in, 0);
    }

    #[tokio::test]
    async fn test_multi_tier() {
        let limiter = MultiTierLimiter::new()
            .add(TokenBucket::new(3, 10))
            .add(SlidingWindow::new(10, 2));

        // First 2 requests pass both
        assert!(limiter.check("key").await.unwrap());
        assert!(limiter.check("key").await.unwrap());
        // 3rd passes token bucket but fails sliding window
        assert!(!limiter.check("key").await.unwrap());
    }
}
