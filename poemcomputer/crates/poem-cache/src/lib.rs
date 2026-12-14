//! PoemAI 缓存系统模块。
//!
//! 提供具有以下功能的缓存系统：
//! - 内存LRU缓存
//! - 基于磁盘的缓存
//! - 多层缓存
//! - TTL支持
//! - 基于标签的失效机制
//!
//! 借鉴 Codex 的 BlockingLruCache 模式：
//! - 运行时自适应：在 Tokio runtime 内正常工作，否则降级为 no-op
//! - SHA-1 内容摘要：用于内容哈希缓存键
//!
//! 文件名称：lib.rs
//! 作者：JensenLi
//! 时间：2026/6

pub mod blocking;
pub mod digest;
pub mod error;
pub mod layered;
pub mod memory;
pub mod primitives;
pub mod semantic;

pub use blocking::BlockingLruCache;
pub use digest::ContentDigest;
pub use error::{CacheError, CacheResult};
pub use layered::{DiskCache, DiskCacheConfig, LayeredCache};
pub use memory::{Cache, MemoryCache};
pub use primitives::{CacheConfig, CacheEntry, CacheKey, CacheStats, EvictionPolicy};
pub use semantic::{BigramSimilarity, SemanticCache, SemanticSimilarityProvider};
