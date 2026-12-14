//! PoemAI Rate Limiter.
//!
//! This crate provides rate limiting with:
//! - Token bucket algorithm
//! - Sliding window algorithm
//! - Multi-tier rate limiting
//! - Per-key rate limiting

pub mod algorithm;
pub mod error;

pub use algorithm::{MultiTierLimiter, RateLimitStatus, RateLimiter, SlidingWindow, TokenBucket};
pub use error::{RateLimitError, RateLimitResult};
