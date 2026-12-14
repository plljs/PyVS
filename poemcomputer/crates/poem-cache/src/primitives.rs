//! 缓存基础类型。
//!
//! 缓存系统的核心类型。

use serde::{Deserialize, Serialize};

/// 缓存键。
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CacheKey(pub String);

impl CacheKey {
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    pub fn from_parts(parts: &[&str]) -> Self {
        Self(parts.join(":"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// 带元数据的缓存条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry<T> {
    /// 缓存的值。
    pub value: T,
    /// 条目创建时间戳。
    pub created_at: i64,
    /// 条目过期时间戳（None 表示永不过期）。
    pub expires_at: Option<i64>,
    /// 条目被访问的次数。
    pub access_count: u64,
    /// 单调递增的插入顺序，用于 FIFO 和确定性策略的平局决胜。
    #[serde(default)]
    pub insertion_order: u64,
    /// 用于分组和失效的标签。
    pub tags: Vec<String>,
}

impl<T> CacheEntry<T> {
    pub fn new(value: T) -> Self {
        Self {
            value,
            created_at: chrono::Utc::now().timestamp(),
            expires_at: None,
            access_count: 0,
            insertion_order: 0,
            tags: Vec::new(),
        }
    }

    pub fn with_ttl(mut self, ttl_seconds: u64) -> Self {
        let ttl = i64::try_from(ttl_seconds).unwrap_or(i64::MAX);
        self.expires_at = Some(self.created_at.saturating_add(ttl));
        self
    }

    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    pub fn is_expired(&self) -> bool {
        if let Some(expires_at) = self.expires_at {
            chrono::Utc::now().timestamp() > expires_at
        } else {
            false
        }
    }

    pub fn touch(&mut self) {
        self.access_count = self.access_count.saturating_add(1);
    }
}

/// 缓存统计信息。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CacheStats {
    /// 条目总数。
    pub entries: usize,
    /// 缓存总大小（字节）。
    pub size_bytes: u64,
    /// 缓存命中次数。
    pub hits: u64,
    /// 缓存未命中次数。
    pub misses: u64,
    /// 淘汰次数。
    pub evictions: u64,
}

impl CacheStats {
    pub fn hit_rate(&self) -> f64 {
        let total = self.hits as u128 + self.misses as u128;
        if total == 0 {
            0.0
        } else {
            self.hits as f64 / total as f64
        }
    }
}

/// 缓存配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheConfig {
    /// 最大条目数。
    pub max_entries: usize,
    /// 最大大小（字节）。
    pub max_size_bytes: u64,
    /// 默认 TTL（秒，0 表示不设置 TTL）。
    pub default_ttl: u64,
    /// 淘汰策略。
    pub eviction_policy: EvictionPolicy,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            max_entries: 1000,
            max_size_bytes: 100 * 1024 * 1024, // 100 MB
            default_ttl: 0,
            eviction_policy: EvictionPolicy::LRU,
        }
    }
}

/// 淘汰策略。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum EvictionPolicy {
    /// 最近最少使用。
    LRU,
    /// 最不经常使用。
    LFU,
    /// 先进先出。
    FIFO,
    /// 基于时间的淘汰。
    TTL,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cache_entry() {
        let entry = CacheEntry::new("value")
            .with_ttl(60)
            .with_tags(vec!["tag1".to_string()]);

        assert!(!entry.is_expired());
        assert_eq!(entry.tags.len(), 1);
    }

    #[test]
    fn test_cache_key_from_parts() {
        let key = CacheKey::from_parts(&["user", "123", "profile"]);
        assert_eq!(key.as_str(), "user:123:profile");
    }

    #[test]
    fn ttl_access_and_hit_rate_arithmetic_saturate_safely() {
        let mut entry = CacheEntry::new("value").with_ttl(u64::MAX);
        assert_eq!(entry.expires_at, Some(i64::MAX));
        entry.access_count = u64::MAX;
        entry.touch();
        assert_eq!(entry.access_count, u64::MAX);

        let stats = CacheStats {
            hits: u64::MAX,
            misses: u64::MAX,
            ..CacheStats::default()
        };
        assert_eq!(stats.hit_rate(), 0.5);
    }
}
