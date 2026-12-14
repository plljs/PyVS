//! 内存池和缓存优化模块。
//!
//! 实现VDOM内存池、对象重用和智能缓存策略，减少内存占用。

use std::collections::HashMap;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

fn read_lock<'a, T>(lock: &'a RwLock<T>, component: &'static str) -> RwLockReadGuard<'a, T> {
    lock.read().unwrap_or_else(|poisoned| {
        tracing::error!(component, "recovering poisoned shared-state read lock");
        poisoned.into_inner()
    })
}

fn write_lock<'a, T>(lock: &'a RwLock<T>, component: &'static str) -> RwLockWriteGuard<'a, T> {
    lock.write().unwrap_or_else(|poisoned| {
        tracing::error!(component, "recovering poisoned shared-state write lock");
        poisoned.into_inner()
    })
}

/// 缓存配置
#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// 最大缓存大小（字节）
    pub max_size_bytes: usize,
    /// 最大条目数
    pub max_entries: usize,
    /// 淘汰策略
    pub eviction_policy: EvictionPolicy,
    /// 条目过期时间（秒）
    pub ttl_secs: u64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            max_size_bytes: 10 * 1024 * 1024, // 10MB
            max_entries: 1000,
            eviction_policy: EvictionPolicy::LRU,
            ttl_secs: 3600, // 1小时
        }
    }
}

/// 淘汰策略
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvictionPolicy {
    /// 最近最少使用
    LRU,
    /// 最不经常使用
    LFU,
    /// 先进先出
    FIFO,
}

/// 缓存条目
#[derive(Debug, Clone)]
pub struct CacheEntry<T> {
    /// 缓存数据
    pub data: T,
    /// 创建时间
    pub created_at: Instant,
    /// 最后访问时间
    pub last_accessed: Instant,
    /// 访问次数
    pub access_count: u64,
    /// 数据大小（字节）
    pub size: usize,
}

/// 智能缓存
pub struct SmartCache<K, V> {
    /// 缓存存储
    storage: RwLock<HashMap<K, CacheEntry<V>>>,
    /// 配置
    config: CacheConfig,
    /// 总大小
    total_size: RwLock<usize>,
    /// 统计信息
    stats: RwLock<CacheStats>,
}

/// 缓存统计
#[derive(Debug, Clone, Default)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    pub total_entries: u64,
    pub total_size_bytes: u64,
}

impl<K: std::hash::Hash + Eq + Clone + std::fmt::Debug, V: Clone> SmartCache<K, V> {
    /// 创建新缓存
    pub fn new(config: CacheConfig) -> Self {
        Self {
            storage: RwLock::new(HashMap::new()),
            config,
            total_size: RwLock::new(0),
            stats: RwLock::new(CacheStats::default()),
        }
    }

    /// 创建默认配置缓存
    pub fn default_cache() -> Self {
        Self::new(CacheConfig::default())
    }

    /// 插入数据
    pub fn put(&self, key: K, value: V, size: usize) -> bool {
        if self.config.max_entries == 0 || size > self.config.max_size_bytes {
            return false;
        }

        let entry = CacheEntry {
            data: value,
            created_at: Instant::now(),
            last_accessed: Instant::now(),
            access_count: 0,
            size,
        };

        let mut storage = write_lock(&self.storage, "smart_cache.storage");
        let mut total_size = write_lock(&self.total_size, "smart_cache.total_size");
        let mut stats = write_lock(&self.stats, "smart_cache.stats");

        // 恢复的大小锁可能包含 panic 前一刻的状态。
        // 在应用变更之前从权威条目中协调它。
        *total_size = storage
            .values()
            .fold(0usize, |total, item| total.saturating_add(item.size));

        // 如果已存在，先移除旧条目
        if let Some(old_entry) = storage.remove(&key) {
            *total_size = total_size.saturating_sub(old_entry.size);
        }

        while storage.len() >= self.config.max_entries
            || total_size.saturating_add(size) > self.config.max_size_bytes
        {
            let Some(key) = self.select_eviction_target(&storage) else {
                break;
            };
            if let Some(evicted) = storage.remove(&key) {
                *total_size = total_size.saturating_sub(evicted.size);
                stats.evictions = stats.evictions.saturating_add(1);
            }
        }

        storage.insert(key, entry);
        *total_size = total_size.saturating_add(size);

        stats.total_entries = storage.len() as u64;
        stats.total_size_bytes = *total_size as u64;

        true
    }

    /// 获取数据
    pub fn get(&self, key: &K) -> Option<V> {
        let mut storage = write_lock(&self.storage, "smart_cache.storage");

        if let Some(entry) = storage.get_mut(key) {
            entry.last_accessed = Instant::now();
            entry.access_count = entry.access_count.saturating_add(1);

            let mut stats = write_lock(&self.stats, "smart_cache.stats");
            stats.hits = stats.hits.saturating_add(1);

            Some(entry.data.clone())
        } else {
            let mut stats = write_lock(&self.stats, "smart_cache.stats");
            stats.misses = stats.misses.saturating_add(1);

            None
        }
    }

    /// 检查是否存在
    pub fn contains(&self, key: &K) -> bool {
        read_lock(&self.storage, "smart_cache.storage").contains_key(key)
    }

    /// 移除数据
    pub fn remove(&self, key: &K) -> Option<V> {
        let mut storage = write_lock(&self.storage, "smart_cache.storage");
        let mut total_size = write_lock(&self.total_size, "smart_cache.total_size");
        *total_size = storage
            .values()
            .fold(0usize, |total, item| total.saturating_add(item.size));

        if let Some(entry) = storage.remove(key) {
            *total_size = total_size.saturating_sub(entry.size);

            let mut stats = write_lock(&self.stats, "smart_cache.stats");
            stats.total_entries = storage.len() as u64;
            stats.total_size_bytes = *total_size as u64;

            Some(entry.data)
        } else {
            None
        }
    }

    /// 清空缓存
    pub fn clear(&self) {
        let mut storage = write_lock(&self.storage, "smart_cache.storage");
        let mut total_size = write_lock(&self.total_size, "smart_cache.total_size");
        let mut stats = write_lock(&self.stats, "smart_cache.stats");

        storage.clear();
        *total_size = 0;
        stats.total_entries = 0;
        stats.total_size_bytes = 0;
    }

    /// 选择淘汰目标
    fn select_eviction_target(&self, storage: &HashMap<K, CacheEntry<V>>) -> Option<K> {
        match self.config.eviction_policy {
            EvictionPolicy::LRU => {
                // 选择最久未访问的
                storage
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_accessed)
                    .map(|(key, _)| key.clone())
            }
            EvictionPolicy::LFU => {
                // 选择访问次数最少的
                storage
                    .iter()
                    .min_by_key(|(_, entry)| entry.access_count)
                    .map(|(key, _)| key.clone())
            }
            EvictionPolicy::FIFO => {
                // 选择最早创建的
                storage
                    .iter()
                    .min_by_key(|(_, entry)| entry.created_at)
                    .map(|(key, _)| key.clone())
            }
        }
    }

    /// 清理过期条目
    pub fn cleanup_expired(&self) -> usize {
        let mut storage = write_lock(&self.storage, "smart_cache.storage");
        let mut total_size = write_lock(&self.total_size, "smart_cache.total_size");
        let mut stats = write_lock(&self.stats, "smart_cache.stats");

        *total_size = storage
            .values()
            .fold(0usize, |total, item| total.saturating_add(item.size));

        let now = Instant::now();
        let ttl = Duration::from_secs(self.config.ttl_secs);

        let initial_count = storage.len();

        storage.retain(|_, entry| {
            let age = now.duration_since(entry.created_at);
            if age > ttl {
                *total_size = total_size.saturating_sub(entry.size);
                stats.evictions = stats.evictions.saturating_add(1);
                false
            } else {
                true
            }
        });

        stats.total_entries = storage.len() as u64;
        stats.total_size_bytes = *total_size as u64;

        initial_count - storage.len()
    }

    /// 获取统计信息
    pub fn get_stats(&self) -> CacheStats {
        read_lock(&self.stats, "smart_cache.stats").clone()
    }

    /// 获取命中率
    pub fn hit_rate(&self) -> f32 {
        let stats = read_lock(&self.stats, "smart_cache.stats");
        let total = u128::from(stats.hits) + u128::from(stats.misses);
        if total == 0 {
            0.0
        } else {
            stats.hits as f32 / total as f32
        }
    }
}

/// 对象池 - 重用对象减少分配开销
pub struct ObjectPool<T> {
    /// 可用对象
    available: RwLock<Vec<T>>,
    /// 对象总数
    total_count: RwLock<usize>,
    /// 最大池大小
    max_size: usize,
    /// 创建函数
    create_fn: Box<dyn Fn() -> T + Send + Sync>,
}

/// RAII lease that automatically returns an object to its pool.
pub struct ObjectPoolLease<'a, T: Clone> {
    pool: &'a ObjectPool<T>,
    // ManuallyDrop 允许 Drop 返回值而不需要基于 Option 的
    // 不变量，该不变量可能被 Deref 观察到。
    object: std::mem::ManuallyDrop<T>,
}

impl<T: Clone> std::ops::Deref for ObjectPoolLease<'_, T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.object
    }
}

impl<T: Clone> std::ops::DerefMut for ObjectPoolLease<'_, T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.object
    }
}

impl<T: Clone> Drop for ObjectPoolLease<'_, T> {
    fn drop(&mut self) {
        // SAFETY: `object` is initialized exactly once by `acquire_lease` and
        // this destructor executes at most once for the lease value.
        let object = unsafe { std::mem::ManuallyDrop::take(&mut self.object) };
        self.pool.release(object);
    }
}

impl<T: Clone> ObjectPool<T> {
    /// 创建新对象池
    pub fn new(max_size: usize, create_fn: impl Fn() -> T + Send + Sync + 'static) -> Self {
        Self {
            available: RwLock::new(Vec::new()),
            total_count: RwLock::new(0),
            max_size,
            create_fn: Box::new(create_fn),
        }
    }

    /// 获取对象
    pub fn acquire(&self) -> T {
        if let Some(obj) = write_lock(&self.available, "object_pool.available").pop() {
            obj
        } else {
            // 用户构造可能引发恐慌，因此不要在持有池锁时调用。
            let object = (self.create_fn)();
            let mut total_count = write_lock(&self.total_count, "object_pool.total_count");
            *total_count = total_count.saturating_add(1);
            object
        }
    }

    /// Acquire an object that is automatically returned when the lease is dropped.
    pub fn acquire_lease(&self) -> ObjectPoolLease<'_, T> {
        ObjectPoolLease {
            pool: self,
            object: std::mem::ManuallyDrop::new(self.acquire()),
        }
    }

    /// 释放对象回池
    pub fn release(&self, obj: T) {
        let mut available = write_lock(&self.available, "object_pool.available");
        let total_count = *read_lock(&self.total_count, "object_pool.total_count");

        // 只有当池未满时才回收
        if available.len() < self.max_size && available.len() < total_count {
            available.push(obj);
        }
    }

    /// 获取池统计
    pub fn get_stats(&self) -> PoolStats {
        PoolStats {
            available_count: read_lock(&self.available, "object_pool.available").len(),
            total_count: *read_lock(&self.total_count, "object_pool.total_count"),
            max_size: self.max_size,
        }
    }

    /// 清空池
    pub fn clear(&self) {
        write_lock(&self.available, "object_pool.available").clear();
    }
}

/// 池统计
#[derive(Debug, Clone)]
pub struct PoolStats {
    pub available_count: usize,
    pub total_count: usize,
    pub max_size: usize,
}

/// 全局缓存实例
pub fn global_config_cache() -> Arc<SmartCache<String, Vec<u8>>> {
    static CACHE: std::sync::OnceLock<Arc<SmartCache<String, Vec<u8>>>> =
        std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| Arc::new(SmartCache::default_cache()))
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn test_smart_cache() {
        let cache = SmartCache::<String, String>::default_cache();

        // 插入数据
        cache.put("key1".to_string(), "value1".to_string(), 10);
        cache.put("key2".to_string(), "value2".to_string(), 20);

        // 获取数据
        assert_eq!(cache.get(&"key1".to_string()), Some("value1".to_string()));
        assert_eq!(cache.get(&"key2".to_string()), Some("value2".to_string()));
        assert_eq!(cache.get(&"key3".to_string()), None);

        // 检查统计
        let stats = cache.get_stats();
        assert_eq!(stats.hits, 2);
        assert_eq!(stats.misses, 1);

        // 检查命中率
        assert_eq!(cache.hit_rate(), 2.0 / 3.0);
    }

    #[test]
    fn test_object_pool() {
        let pool = ObjectPool::new(10, || 0);

        // 获取对象
        let obj1 = pool.acquire();
        let obj2 = pool.acquire();

        // 释放对象
        pool.release(obj1);
        pool.release(obj2);

        // 检查池状态
        let stats = pool.get_stats();
        assert_eq!(stats.available_count, 2);
        assert_eq!(stats.total_count, 2);

        // 再次获取应该从池中取
        let obj3 = pool.acquire();
        assert_eq!(obj3, 0);
        let stats = pool.get_stats();
        assert_eq!(stats.available_count, 1);
    }

    #[test]
    fn smart_cache_recovers_poisoned_locks_and_reconciles_size() {
        let cache = SmartCache::<String, String>::default_cache();
        assert!(cache.put("before".into(), "value".into(), 5));

        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _storage = cache.storage.write().expect("initial storage lock");
            panic!("poison storage lock");
        }));
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let mut total_size = cache.total_size.write().expect("initial size lock");
            *total_size = usize::MAX;
            panic!("poison size lock");
        }));
        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _stats = cache.stats.write().expect("initial stats lock");
            panic!("poison stats lock");
        }));

        assert!(cache.put("after".into(), "second".into(), 7));
        assert_eq!(cache.get(&"before".into()), Some("value".into()));
        assert_eq!(cache.get(&"after".into()), Some("second".into()));
        let stats = cache.get_stats();
        assert_eq!(stats.total_entries, 2);
        assert_eq!(stats.total_size_bytes, 12);
    }

    #[test]
    fn smart_cache_rejects_entries_that_can_never_fit() {
        let cache = SmartCache::<String, String>::new(CacheConfig {
            max_size_bytes: 4,
            max_entries: 1,
            ..CacheConfig::default()
        });

        assert!(!cache.put("oversized".into(), "value".into(), 5));
        assert!(!cache.contains(&"oversized".into()));
        assert_eq!(cache.get_stats().total_entries, 0);
    }

    #[test]
    fn object_pool_recovers_poison_and_constructor_panic_does_not_poison() {
        let fail_first = Arc::new(AtomicBool::new(true));
        let fail_for_constructor = Arc::clone(&fail_first);
        let pool = ObjectPool::new(2, move || {
            assert!(
                !fail_for_constructor.swap(false, Ordering::SeqCst),
                "constructor panic"
            );
            42
        });

        let first = catch_unwind(AssertUnwindSafe(|| pool.acquire()));
        assert!(first.is_err());
        assert_eq!(pool.acquire(), 42);

        let _ = catch_unwind(AssertUnwindSafe(|| {
            let _available = pool.available.write().expect("initial available lock");
            panic!("poison available lock");
        }));
        pool.release(42);
        assert_eq!(pool.acquire(), 42);
        assert_eq!(pool.get_stats().total_count, 1);
    }

    #[test]
    fn object_pool_lease_returns_mutated_object_on_scope_exit() {
        let pool = ObjectPool::new(1, String::new);
        {
            let mut lease = pool.acquire_lease();
            lease.push_str("reused");
            assert_eq!(pool.get_stats().available_count, 0);
        }
        assert_eq!(pool.get_stats().available_count, 1);
        assert_eq!(pool.acquire(), "reused");
    }
}
