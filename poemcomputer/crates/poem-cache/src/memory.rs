//! 带 LRU 淘汰的内存缓存。

use crate::error::{CacheError, CacheResult};
use crate::primitives::*;
use async_trait::async_trait;
use lru::LruCache;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::sync::RwLock;

/// 不同存储实现通用的缓存 trait。
#[async_trait]
pub trait Cache: Send + Sync {
    /// 从缓存中获取值。
    async fn get(&self, key: &CacheKey) -> CacheResult<Option<Vec<u8>>>;

    /// 在缓存中设置值。
    async fn set(&self, key: CacheKey, value: Vec<u8>) -> CacheResult<()>;

    /// 设置带 TTL 的值。
    async fn set_with_ttl(
        &self,
        key: CacheKey,
        value: Vec<u8>,
        ttl_seconds: u64,
    ) -> CacheResult<()>;

    /// 从缓存中移除值。
    async fn remove(&self, key: &CacheKey) -> CacheResult<bool>;

    /// 检查键是否存在。
    async fn contains(&self, key: &CacheKey) -> CacheResult<bool>;

    /// 清除所有条目。
    async fn clear(&self) -> CacheResult<()>;

    /// 获取缓存统计信息。
    async fn stats(&self) -> CacheStats;
}

/// 内存 LRU 缓存。
#[derive(Debug)]
pub struct MemoryCache {
    /// LRU 缓存存储。
    cache: Arc<RwLock<LruCache<CacheKey, CacheEntry<Vec<u8>>>>>,
    /// 缓存配置。
    config: CacheConfig,
    /// 统计信息。
    hits: AtomicU64,
    misses: AtomicU64,
    evictions: AtomicU64,
    insertion_clock: AtomicU64,
    /// 用于失效的标签索引。
    tags: Arc<RwLock<HashMap<String, Vec<CacheKey>>>>,
}

impl MemoryCache {
    /// 创建新的内存缓存。
    pub fn new(config: CacheConfig) -> Self {
        let size = config.max_entries.max(1);

        Self {
            cache: Arc::new(RwLock::new(LruCache::new(size))),
            config,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
            insertion_clock: AtomicU64::new(0),
            tags: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 使用默认配置创建。
    pub fn with_capacity(capacity: usize) -> Self {
        let config = CacheConfig {
            max_entries: capacity,
            ..Default::default()
        };
        Self::new(config)
    }

    /// 使带有指定标签的所有条目失效。
    pub async fn invalidate_tag(&self, tag: &str) -> CacheResult<usize> {
        let mut cache = self.cache.write().await;
        let mut tags = self.tags.write().await;

        if let Some(keys) = tags.remove(tag) {
            let mut count = 0usize;
            for key in keys {
                if cache.pop(&key).is_some() {
                    count = count.saturating_add(1);
                }
            }
            Ok(count)
        } else {
            Ok(0)
        }
    }

    /// 从缓存中获取类型化的值。
    pub async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        key: &CacheKey,
    ) -> CacheResult<Option<T>> {
        if let Some(data) = self.get(key).await? {
            let value = serde_json::from_slice(&data)
                .map_err(|e| CacheError::Deserialization(e.to_string()))?;
            Ok(Some(value))
        } else {
            Ok(None)
        }
    }

    /// 在缓存中设置类型化的值。
    pub async fn set_json<T: serde::Serialize>(&self, key: CacheKey, value: &T) -> CacheResult<()> {
        let data =
            serde_json::to_vec(value).map_err(|e| CacheError::Serialization(e.to_string()))?;
        self.set(key, data).await
    }

    /// 设置带 TTL 的类型化值。
    pub async fn set_json_with_ttl<T: serde::Serialize>(
        &self,
        key: CacheKey,
        value: &T,
        ttl_seconds: u64,
    ) -> CacheResult<()> {
        let data =
            serde_json::to_vec(value).map_err(|e| CacheError::Serialization(e.to_string()))?;
        self.set_with_ttl(key, data, ttl_seconds).await
    }

    /// 设置带标签及可选 TTL 的值。
    pub async fn set_with_tags(
        &self,
        key: CacheKey,
        value: Vec<u8>,
        tags: Vec<String>,
        ttl_seconds: Option<u64>,
    ) -> CacheResult<()> {
        let mut entry = CacheEntry::new(value).with_tags(tags);
        if let Some(ttl) = ttl_seconds.filter(|ttl| *ttl > 0) {
            entry = entry.with_ttl(ttl);
        }
        self.insert_entry(key, entry).await
    }

    async fn insert_entry(&self, key: CacheKey, mut entry: CacheEntry<Vec<u8>>) -> CacheResult<()> {
        if self.config.max_entries == 0
            || self.config.max_size_bytes == 0
            || entry.value.len() as u64 > self.config.max_size_bytes
        {
            return Err(CacheError::CacheFull);
        }
        let mut cache = self.cache.write().await;
        let mut tags = self.tags.write().await;
        entry.insertion_order = self
            .insertion_clock
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);

        if let Some(replaced) = cache.pop(&key) {
            remove_tag_references(&mut tags, &key, &replaced.tags);
        }
        let mut current_size = cache.iter().fold(0u64, |total, (_, candidate)| {
            total.saturating_add(candidate.value.len() as u64)
        });
        while cache.len() >= self.config.max_entries
            || current_size.saturating_add(entry.value.len() as u64) > self.config.max_size_bytes
        {
            let Some(candidate_key) = eviction_candidate(&cache, &self.config.eviction_policy)
            else {
                return Err(CacheError::CacheFull);
            };
            if let Some(evicted) = cache.pop(&candidate_key) {
                current_size = current_size.saturating_sub(evicted.value.len() as u64);
                remove_tag_references(&mut tags, &candidate_key, &evicted.tags);
                increment_saturating(&self.evictions);
            }
        }
        cache.put(key.clone(), entry.clone());
        for tag in &entry.tags {
            let keys = tags.entry(tag.clone()).or_default();
            if !keys.contains(&key) {
                keys.push(key.clone());
            }
        }
        Ok(())
    }
}

#[async_trait]
impl Cache for MemoryCache {
    async fn get(&self, key: &CacheKey) -> CacheResult<Option<Vec<u8>>> {
        if self.config.max_entries == 0 {
            increment_saturating(&self.misses);
            return Ok(None);
        }
        let mut cache = self.cache.write().await;

        if let Some(entry) = cache.get_mut(key) {
            if entry.is_expired() {
                let expired = cache.pop(key);
                drop(cache);
                if let Some(expired) = expired {
                    let mut tags = self.tags.write().await;
                    remove_tag_references(&mut tags, key, &expired.tags);
                }
                increment_saturating(&self.misses);
                return Ok(None);
            }

            entry.touch();
            increment_saturating(&self.hits);
            Ok(Some(entry.value.clone()))
        } else {
            increment_saturating(&self.misses);
            Ok(None)
        }
    }

    async fn set(&self, key: CacheKey, value: Vec<u8>) -> CacheResult<()> {
        self.set_with_ttl(key, value, self.config.default_ttl).await
    }

    async fn set_with_ttl(
        &self,
        key: CacheKey,
        value: Vec<u8>,
        ttl_seconds: u64,
    ) -> CacheResult<()> {
        let mut entry = CacheEntry::new(value);
        if ttl_seconds > 0 {
            entry = entry.with_ttl(ttl_seconds);
        }
        self.insert_entry(key, entry).await
    }

    async fn remove(&self, key: &CacheKey) -> CacheResult<bool> {
        let mut cache = self.cache.write().await;
        let removed = cache.pop(key);
        drop(cache);
        if let Some(entry) = &removed {
            let mut tags = self.tags.write().await;
            remove_tag_references(&mut tags, key, &entry.tags);
        }
        Ok(removed.is_some())
    }

    async fn contains(&self, key: &CacheKey) -> CacheResult<bool> {
        let cache = self.cache.read().await;
        if let Some(entry) = cache.peek(key) {
            Ok(!entry.is_expired())
        } else {
            Ok(false)
        }
    }

    async fn clear(&self) -> CacheResult<()> {
        let mut cache = self.cache.write().await;
        let mut tags = self.tags.write().await;

        cache.clear();
        tags.clear();

        Ok(())
    }

    async fn stats(&self) -> CacheStats {
        let cache = self.cache.read().await;

        CacheStats {
            entries: cache.len(),
            size_bytes: cache.iter().fold(0u64, |total, (_, entry)| {
                total.saturating_add(entry.value.len() as u64)
            }),
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            evictions: self.evictions.load(Ordering::Relaxed),
        }
    }
}

fn increment_saturating(counter: &AtomicU64) {
    let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        Some(value.saturating_add(1))
    });
}

fn eviction_candidate(
    cache: &LruCache<CacheKey, CacheEntry<Vec<u8>>>,
    policy: &EvictionPolicy,
) -> Option<CacheKey> {
    match policy {
        EvictionPolicy::LRU => cache.iter().last().map(|(key, _)| key.clone()),
        EvictionPolicy::LFU => cache
            .iter()
            .min_by_key(|(_, entry)| (entry.access_count, entry.insertion_order))
            .map(|(key, _)| key.clone()),
        EvictionPolicy::FIFO => cache
            .iter()
            .min_by_key(|(_, entry)| entry.insertion_order)
            .map(|(key, _)| key.clone()),
        EvictionPolicy::TTL => cache
            .iter()
            .min_by_key(|(_, entry)| (entry.expires_at.unwrap_or(i64::MAX), entry.insertion_order))
            .map(|(key, _)| key.clone()),
    }
}

fn remove_tag_references(
    tags: &mut HashMap<String, Vec<CacheKey>>,
    key: &CacheKey,
    entry_tags: &[String],
) {
    for tag in entry_tags {
        let remove_tag = if let Some(keys) = tags.get_mut(tag) {
            keys.retain(|candidate| candidate != key);
            keys.is_empty()
        } else {
            false
        };
        if remove_tag {
            tags.remove(tag);
        }
    }
}

impl Default for MemoryCache {
    fn default() -> Self {
        Self::new(CacheConfig::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[tokio::test]
    async fn test_memory_cache_basic() {
        let cache = MemoryCache::with_capacity(100);

        let key = CacheKey::new("test");
        cache.set(key.clone(), b"value".to_vec()).await.unwrap();

        let value = cache.get(&key).await.unwrap();
        assert_eq!(value, Some(b"value".to_vec()));
    }

    #[tokio::test]
    async fn test_memory_cache_stats() {
        let cache = MemoryCache::with_capacity(100);

        let key = CacheKey::new("test");
        cache.set(key.clone(), b"value".to_vec()).await.unwrap();

        // 命中
        let _ = cache.get(&key).await;
        // 未命中
        let _ = cache.get(&CacheKey::new("missing")).await;

        let stats = cache.stats().await;
        assert_eq!(stats.hits, 1);
        assert_eq!(stats.misses, 1);
    }

    #[tokio::test]
    async fn test_memory_cache_json() {
        let cache = MemoryCache::with_capacity(100);

        let key = CacheKey::new("json");
        let data = serde_json::json!({"name": "test", "value": 42});

        cache.set_json(key.clone(), &data).await.unwrap();

        let retrieved: Option<serde_json::Value> = cache.get_json(&key).await.unwrap();
        assert_eq!(retrieved, Some(data));
    }

    #[tokio::test]
    async fn test_memory_cache_ttl() {
        let cache = MemoryCache::with_capacity(100);

        let key = CacheKey::new("ttl");
        cache
            .set_with_ttl(key.clone(), b"value".to_vec(), 1)
            .await
            .unwrap();

        // 应立即存在
        assert!(cache.get(&key).await.unwrap().is_some());

        // 等待过期
        tokio::time::sleep(tokio::time::Duration::from_secs(2)).await;

        // 应已过期
        assert!(cache.get(&key).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn zero_capacity_fails_closed_without_lru_panic() {
        let cache = MemoryCache::with_capacity(0);
        let key = CacheKey::new("disabled");
        assert!(matches!(
            cache.set(key.clone(), b"value".to_vec()).await,
            Err(CacheError::CacheFull)
        ));
        assert!(cache.get(&key).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn real_capacity_eviction_updates_stats() {
        let cache = MemoryCache::with_capacity(1);
        cache
            .set(CacheKey::new("first"), b"one".to_vec())
            .await
            .unwrap();
        cache
            .set(CacheKey::new("second"), b"two".to_vec())
            .await
            .unwrap();
        let stats = cache.stats().await;
        assert_eq!(stats.entries, 1);
        assert_eq!(stats.evictions, 1);
    }

    #[tokio::test]
    async fn byte_capacity_rejects_oversized_values_and_evicts_to_fit() {
        let cache = MemoryCache::new(CacheConfig {
            max_entries: 10,
            max_size_bytes: 5,
            ..CacheConfig::default()
        });
        assert!(matches!(
            cache.set(CacheKey::new("huge"), vec![0; 6]).await,
            Err(CacheError::CacheFull)
        ));
        cache.set(CacheKey::new("first"), vec![1; 3]).await.unwrap();
        cache
            .set(CacheKey::new("second"), vec![2; 3])
            .await
            .unwrap();
        assert!(cache.get(&CacheKey::new("first")).await.unwrap().is_none());
        assert_eq!(cache.stats().await.size_bytes, 3);
    }

    #[tokio::test]
    async fn public_tagged_insert_can_be_invalidated() {
        let cache = MemoryCache::with_capacity(4);
        cache
            .set_with_tags(
                CacheKey::new("tagged"),
                b"value".to_vec(),
                vec!["group".to_string()],
                None,
            )
            .await
            .unwrap();
        assert_eq!(cache.invalidate_tag("group").await.unwrap(), 1);
        assert!(cache.get(&CacheKey::new("tagged")).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn fifo_and_lfu_policies_are_not_silently_treated_as_lru() {
        let fifo = MemoryCache::new(CacheConfig {
            max_entries: 2,
            eviction_policy: EvictionPolicy::FIFO,
            ..CacheConfig::default()
        });
        fifo.set(CacheKey::new("old"), b"1".to_vec()).await.unwrap();
        fifo.set(CacheKey::new("new"), b"2".to_vec()).await.unwrap();
        let _ = fifo.get(&CacheKey::new("old")).await.unwrap();
        fifo.set(CacheKey::new("third"), b"3".to_vec())
            .await
            .unwrap();
        assert!(fifo.get(&CacheKey::new("old")).await.unwrap().is_none());

        let lfu = MemoryCache::new(CacheConfig {
            max_entries: 2,
            eviction_policy: EvictionPolicy::LFU,
            ..CacheConfig::default()
        });
        lfu.set(CacheKey::new("cold"), b"1".to_vec()).await.unwrap();
        lfu.set(CacheKey::new("hot"), b"2".to_vec()).await.unwrap();
        let _ = lfu.get(&CacheKey::new("hot")).await.unwrap();
        lfu.set(CacheKey::new("third"), b"3".to_vec())
            .await
            .unwrap();
        assert!(lfu.get(&CacheKey::new("cold")).await.unwrap().is_none());
        assert!(lfu.get(&CacheKey::new("hot")).await.unwrap().is_some());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn invalidation_and_clear_share_one_lock_order() {
        let cache = Arc::new(MemoryCache::with_capacity(4));
        let key = CacheKey::new("tagged");
        let entry = CacheEntry::new(b"value".to_vec()).with_tags(vec!["group".into()]);
        cache.cache.write().await.put(key.clone(), entry);
        cache.tags.write().await.insert("group".into(), vec![key]);

        let invalidate_cache = Arc::clone(&cache);
        let clear_cache = Arc::clone(&cache);
        let (invalidate_result, clear_result) =
            tokio::time::timeout(std::time::Duration::from_secs(1), async move {
                tokio::join!(
                    invalidate_cache.invalidate_tag("group"),
                    clear_cache.clear()
                )
            })
            .await
            .expect("cache/tag operations must not deadlock");
        invalidate_result.unwrap();
        clear_result.unwrap();
    }
}
