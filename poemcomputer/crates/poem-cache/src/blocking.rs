//! 阻塞式 LRU 缓存。
//!
//! 借鉴 Codex 的 BlockingLruCache 实现。
//! 运行时自适应：在 Tokio 运行时内正常工作，否则降级为空操作。

use crate::primitives::EvictionPolicy;
use crate::primitives::{CacheConfig, CacheStats};
use lru::LruCache;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;

fn lock_recover<'a, T>(lock: &'a Mutex<T>, component: &'static str) -> MutexGuard<'a, T> {
    lock.lock().unwrap_or_else(|poisoned| {
        tracing::error!(component, "recovering poisoned blocking cache lock");
        poisoned.into_inner()
    })
}

/// 阻塞式 LRU 缓存。
///
/// 在 Tokio 运行时内使用 Mutex 保护 LRU 缓存。
/// 在运行时外调用时降级为空操作（缓存被禁用，值总是重新计算）。
pub struct BlockingLruCache<K, V> {
    /// 内部 LRU 缓存。
    cache: Mutex<LruCache<K, V>>,
    /// 配置。
    config: CacheConfig,
    /// 统计。
    stats: Mutex<CacheStats>,
    metadata: Mutex<HashMap<K, BlockingEntryMetadata>>,
    insertion_clock: AtomicU64,
    weight: Arc<dyn Fn(&K, &V) -> u64 + Send + Sync>,
}

#[derive(Clone, Copy)]
struct BlockingEntryMetadata {
    weight: u64,
    expires_at: Option<Instant>,
    access_count: u64,
    insertion_order: u64,
}

impl<K, V> BlockingLruCache<K, V>
where
    K: std::hash::Hash + Eq + Clone,
    V: Clone,
{
    /// 创建新的 Blocking LRU Cache。
    pub fn new(config: CacheConfig) -> Self {
        Self::new_weighted(config, |key, value| {
            std::mem::size_of_val(key).saturating_add(std::mem::size_of_val(value)) as u64
        })
    }

    /// 使用应用专属的保留大小估算器创建缓存。
    pub fn new_weighted(
        config: CacheConfig,
        weight: impl Fn(&K, &V) -> u64 + Send + Sync + 'static,
    ) -> Self {
        // lru 0.7 无法安全地对零容量缓存执行 put。
        // 保留一个惰性的后备分配，并将零容量明确作为禁用模式。
        let size = config.max_entries.max(1);

        Self {
            cache: Mutex::new(LruCache::new(size)),
            config,
            stats: Mutex::new(CacheStats::default()),
            metadata: Mutex::new(HashMap::new()),
            insertion_clock: AtomicU64::new(0),
            weight: Arc::new(weight),
        }
    }

    /// 创建默认配置的缓存。
    pub fn with_capacity(capacity: usize) -> Self {
        Self::new(CacheConfig {
            max_entries: capacity,
            ..Default::default()
        })
    }

    /// 检查是否在 Tokio 运行时内。
    fn is_in_runtime() -> bool {
        Handle::try_current().is_ok()
    }

    fn is_enabled(&self) -> bool {
        self.config.max_entries > 0 && self.config.max_size_bytes > 0 && Self::is_in_runtime()
    }

    fn expires_at(&self) -> Option<Instant> {
        (self.config.default_ttl > 0)
            .then(|| Instant::now().checked_add(Duration::from_secs(self.config.default_ttl)))
            .flatten()
    }

    /// 获取值（如果存在）。
    ///
    /// 在运行时外返回 None（降级为空操作）。
    pub fn get(&self, key: &K) -> Option<V> {
        self.lookup(key, true)
    }

    fn lookup(&self, key: &K, record_lookup: bool) -> Option<V> {
        if !self.is_enabled() {
            return None;
        }

        let mut cache = lock_recover(&self.cache, "blocking_cache.entries");
        let mut metadata = lock_recover(&self.metadata, "blocking_cache.metadata");
        let expired = metadata
            .get(key)
            .and_then(|entry| entry.expires_at)
            .is_some_and(|expires_at| Instant::now() >= expires_at);
        let value = if expired {
            cache.pop(key);
            metadata.remove(key);
            None
        } else {
            let value = cache.get(key).cloned();
            if value.is_some()
                && let Some(entry) = metadata.get_mut(key)
            {
                entry.access_count = entry.access_count.saturating_add(1);
            }
            value
        };
        let entries = cache.len();
        let size_bytes = metadata
            .values()
            .fold(0u64, |total, entry| total.saturating_add(entry.weight));
        drop(metadata);
        drop(cache);
        let mut stats = lock_recover(&self.stats, "blocking_cache.stats");
        stats.entries = entries;
        stats.size_bytes = size_bytes;
        if record_lookup {
            if value.is_some() {
                stats.hits = stats.hits.saturating_add(1);
            } else {
                stats.misses = stats.misses.saturating_add(1);
            }
        }
        value
    }

    /// 获取或插入值。
    ///
    /// `f` 是计算函数，在运行时外直接调用 f（缓存被禁用）。
    pub fn get_or_insert_with<F>(&self, key: K, f: F) -> V
    where
        F: FnOnce() -> V,
    {
        if !self.is_enabled() {
            // 降级为空操作：直接计算值
            return f();
        }

        if let Some(value) = self.lookup(&key, true) {
            return value;
        }

        // 持有内部缓存锁时绝不能运行用户代码。
        let computed = f();
        if let Some(existing) = self.lookup(&key, false) {
            return existing;
        }
        self.insert_internal(key, computed.clone());
        computed
    }

    /// 获取或尝试插入值。
    ///
    /// `f` 是计算函数，返回 Result。
    pub fn get_or_try_insert_with<F, E>(&self, key: K, f: F) -> Result<V, E>
    where
        F: FnOnce() -> Result<V, E>,
    {
        if !self.is_enabled() {
            return f();
        }

        if let Some(value) = self.lookup(&key, true) {
            return Ok(value);
        }

        let computed = f()?;
        if let Some(existing) = self.lookup(&key, false) {
            return Ok(existing);
        }
        self.insert_internal(key, computed.clone());
        Ok(computed)
    }

    /// 插入值。
    pub fn insert(&self, key: K, value: V) {
        if !self.is_enabled() {
            return;
        }

        self.insert_internal(key, value);
    }

    fn insert_internal(&self, key: K, value: V) {
        let weight = (self.weight)(&key, &value);
        if weight > self.config.max_size_bytes {
            tracing::warn!(
                weight,
                max_size = self.config.max_size_bytes,
                "blocking cache entry exceeds byte budget"
            );
            return;
        }
        let insertion_order = self
            .insertion_clock
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let mut cache = lock_recover(&self.cache, "blocking_cache.entries");
        let mut metadata = lock_recover(&self.metadata, "blocking_cache.metadata");
        cache.pop(&key);
        metadata.remove(&key);

        let mut total_weight = metadata
            .values()
            .fold(0u64, |total, entry| total.saturating_add(entry.weight));
        let mut evicted = 0u64;
        while cache.len() >= self.config.max_entries
            || total_weight.saturating_add(weight) > self.config.max_size_bytes
        {
            let candidate = match self.config.eviction_policy {
                EvictionPolicy::LRU => cache.iter().last().map(|(key, _)| key.clone()),
                EvictionPolicy::LFU => metadata
                    .iter()
                    .min_by_key(|(_, entry)| (entry.access_count, entry.insertion_order))
                    .map(|(key, _)| key.clone()),
                EvictionPolicy::FIFO => metadata
                    .iter()
                    .min_by_key(|(_, entry)| entry.insertion_order)
                    .map(|(key, _)| key.clone()),
                EvictionPolicy::TTL => metadata
                    .iter()
                    .min_by_key(|(_, entry)| {
                        (
                            entry.expires_at.unwrap_or_else(far_future),
                            entry.insertion_order,
                        )
                    })
                    .map(|(key, _)| key.clone()),
            };
            let Some(candidate) = candidate else {
                return;
            };
            cache.pop(&candidate);
            if let Some(removed) = metadata.remove(&candidate) {
                total_weight = total_weight.saturating_sub(removed.weight);
                evicted = evicted.saturating_add(1);
            }
        }
        cache.put(key.clone(), value);
        metadata.insert(
            key,
            BlockingEntryMetadata {
                weight,
                expires_at: self.expires_at(),
                access_count: 0,
                insertion_order,
            },
        );
        let entries = cache.len();
        let size_bytes = total_weight.saturating_add(weight);
        drop(metadata);
        drop(cache);
        let mut stats = lock_recover(&self.stats, "blocking_cache.stats");
        stats.entries = entries;
        stats.size_bytes = size_bytes;
        stats.evictions = stats.evictions.saturating_add(evicted);
    }

    /// 移除值。
    pub fn remove(&self, key: &K) -> Option<V> {
        if !self.is_enabled() {
            return None;
        }

        let mut cache = lock_recover(&self.cache, "blocking_cache.entries");
        let mut metadata = lock_recover(&self.metadata, "blocking_cache.metadata");
        let removed = cache.pop(key);
        metadata.remove(key);
        let entries = cache.len();
        let size_bytes = metadata
            .values()
            .fold(0u64, |total, entry| total.saturating_add(entry.weight));
        drop(metadata);
        drop(cache);
        let mut stats = lock_recover(&self.stats, "blocking_cache.stats");
        stats.entries = entries;
        stats.size_bytes = size_bytes;
        removed
    }

    /// 清空 cache。
    pub fn clear(&self) {
        if !self.is_enabled() {
            return;
        }

        let mut cache = lock_recover(&self.cache, "blocking_cache.entries");
        let mut metadata = lock_recover(&self.metadata, "blocking_cache.metadata");
        let mut stats = lock_recover(&self.stats, "blocking_cache.stats");

        cache.clear();
        metadata.clear();
        *stats = CacheStats::default();
    }

    /// 获取统计。
    pub fn stats(&self) -> CacheStats {
        let stats = lock_recover(&self.stats, "blocking_cache.stats");
        stats.clone()
    }

    /// 获取条目数。
    pub fn len(&self) -> usize {
        if !self.is_enabled() {
            return 0;
        }

        let cache = lock_recover(&self.cache, "blocking_cache.entries");
        cache.len()
    }

    /// 判断是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 直接访问 cache（用于复杂操作）。
    pub fn with_mut<F, R>(&self, f: F) -> R
    where
        F: FnOnce(&mut LruCache<K, V>) -> R,
        R: Default,
    {
        if !self.is_enabled() {
            // 返回默认值或抛出错误
            // 这里返回一个空 cache 的结果
            let mut empty_cache = LruCache::new(1);
            return f(&mut empty_cache);
        }

        let mut cache = lock_recover(&self.cache, "blocking_cache.entries");
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&mut cache)));
        let entries = cache
            .iter()
            .rev()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<Vec<_>>();
        cache.clear();
        drop(cache);
        lock_recover(&self.metadata, "blocking_cache.metadata").clear();
        for (key, value) in entries {
            self.insert_internal(key, value);
        }
        match outcome {
            Ok(result) => result,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }
}

fn far_future() -> Instant {
    Instant::now()
        .checked_add(Duration::from_secs(100 * 365 * 24 * 60 * 60))
        .unwrap_or_else(Instant::now)
}

impl<K, V> Default for BlockingLruCache<K, V>
where
    K: std::hash::Hash + Eq + Clone,
    V: Clone,
{
    fn default() -> Self {
        Self::new(CacheConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[test]
    fn test_blocking_cache_basic() {
        let cache = BlockingLruCache::<String, String>::with_capacity(100);

        // 在测试中（没有运行时），应该降级为空操作
        cache.insert("key".to_string(), "value".to_string());

        // 应该返回 None（因为不在运行时内）
        let _result = cache.get(&"key".to_string());
        // 注意：在 #[test] 中，Handle::try_current() 可能失败，所以这里测试降级行为

        // 直接使用 get_or_insert_with
        let value = cache.get_or_insert_with("key".to_string(), || "computed".to_string());
        assert_eq!(value, "computed");
    }

    #[test]
    fn test_blocking_cache_stats() {
        let cache = BlockingLruCache::<String, String>::with_capacity(100);

        let stats = cache.stats();
        assert_eq!(stats.hits, 0);
        assert_eq!(stats.misses, 0);
    }

    #[tokio::test]
    async fn test_blocking_cache_in_runtime() {
        let cache = BlockingLruCache::<String, String>::with_capacity(100);

        // 在 Tokio 运行时内，应该正常工作
        cache.insert("key".to_string(), "value".to_string());

        let result = cache.get(&"key".to_string());
        assert_eq!(result, Some("value".to_string()));

        let stats = cache.stats();
        assert_eq!(stats.hits, 1);
    }

    #[tokio::test]
    async fn test_blocking_cache_eviction() {
        let cache = BlockingLruCache::<String, String>::with_capacity(2);

        cache.insert("a".to_string(), "1".to_string());
        cache.insert("b".to_string(), "2".to_string());
        cache.insert("c".to_string(), "3".to_string()); // 应该驱逐 "a"

        // LRU 驱逐 "a" 后，get 返回 None
        assert!(cache.get(&"a".to_string()).is_none());
        assert_eq!(cache.get(&"b".to_string()), Some("2".to_string()));
        assert_eq!(cache.get(&"c".to_string()), Some("3".to_string()));

        let stats = cache.stats();
        assert_eq!(stats.evictions, 1);
        assert_eq!(stats.entries, 2);
    }

    #[tokio::test]
    async fn weighted_byte_budget_is_enforced() {
        let cache = BlockingLruCache::new_weighted(
            CacheConfig {
                max_entries: 10,
                max_size_bytes: 5,
                ..CacheConfig::default()
            },
            |_key: &String, value: &String| value.len() as u64,
        );
        cache.insert("first".into(), "123".into());
        cache.insert("second".into(), "456".into());
        assert!(cache.get(&"first".to_string()).is_none());
        assert_eq!(cache.get(&"second".to_string()).as_deref(), Some("456"));
        assert_eq!(cache.stats().size_bytes, 3);
        cache.insert("oversized".into(), "123456".into());
        assert!(cache.get(&"oversized".to_string()).is_none());
    }

    #[tokio::test]
    async fn default_ttl_expires_entries_and_updates_size() {
        let cache = BlockingLruCache::new_weighted(
            CacheConfig {
                default_ttl: 1,
                ..CacheConfig::default()
            },
            |_key: &String, value: &String| value.len() as u64,
        );
        cache.insert("ttl".into(), "value".into());
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert!(cache.get(&"ttl".to_string()).is_none());
        assert_eq!(cache.stats().entries, 0);
        assert_eq!(cache.stats().size_bytes, 0);
    }

    #[tokio::test]
    async fn fifo_policy_does_not_become_lru_after_access() {
        let cache = BlockingLruCache::<String, String>::new(CacheConfig {
            max_entries: 2,
            eviction_policy: EvictionPolicy::FIFO,
            ..CacheConfig::default()
        });
        cache.insert("old".into(), "1".into());
        cache.insert("new".into(), "2".into());
        assert!(cache.get(&"old".to_string()).is_some());
        cache.insert("third".into(), "3".into());
        assert!(cache.get(&"old".to_string()).is_none());
        assert!(cache.get(&"new".to_string()).is_some());
    }

    #[tokio::test]
    async fn user_factory_runs_without_internal_locks() {
        let cache = BlockingLruCache::<String, String>::with_capacity(4);
        let outer = cache.get_or_insert_with("outer".into(), || {
            cache.insert("inner".into(), "nested".into());
            "computed".to_string()
        });

        assert_eq!(outer, "computed");
        assert_eq!(cache.get(&"inner".into()), Some("nested".into()));
        assert_eq!(cache.len(), 2);
    }

    #[tokio::test]
    async fn factory_panic_does_not_poison_cache_and_poisoned_locks_recover() {
        let cache = BlockingLruCache::<String, String>::with_capacity(4);
        let panic_result = catch_unwind(AssertUnwindSafe(|| {
            cache.get_or_insert_with("panic".into(), || -> String {
                panic!("factory panic");
            })
        }));
        assert!(panic_result.is_err());

        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _entries = cache.cache.lock().expect("initial cache lock");
            panic!("poison entries");
        }));
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _stats = cache.stats.lock().expect("initial stats lock");
            panic!("poison stats");
        }));
        cache.insert("after".into(), "recovered".into());
        assert_eq!(cache.get(&"after".into()), Some("recovered".into()));
        assert_eq!(cache.stats().hits, 1);
    }

    #[tokio::test]
    async fn zero_capacity_is_disabled_without_lru_panic() {
        let cache = BlockingLruCache::<String, String>::with_capacity(0);
        cache.insert("ignored".into(), "value".into());
        assert_eq!(
            cache.get_or_insert_with("computed".into(), || "value".into()),
            "value"
        );
        assert!(cache.is_empty());
    }
}
