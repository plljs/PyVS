//! 配置缓存系统。
//!
//! 提供基于 cwd hash 的配置缓存，避免重复加载相同工作目录的配置。
//! 支持缓存过期和手动清除。

use crate::schema::ResolvedConfig;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// 配置缓存条目。
struct CacheEntry {
    /// 缓存的配置。
    config: Arc<ResolvedConfig>,
    /// 缓存时间。
    cached_at: Instant,
}

/// 配置缓存管理器。
///
/// 使用全局单例模式，避免重复加载相同 cwd 的配置。
/// 缓存会在以下情况下失效：
/// - 超过 TTL（默认 30 秒）
/// - 手动清除
/// 配置写入器在成功更新后必须调用 `invalidate`；TTL 是外部编辑的回退机制。
pub struct ConfigCache {
    /// 以规范化路径为键的缓存存储；哈希值不作为标识。
    cache: Mutex<HashMap<PathBuf, CacheEntry>>,
    /// 缓存 TTL。
    ttl: Duration,
}

impl ConfigCache {
    /// 创建新的缓存管理器。
    pub fn new(ttl: Duration) -> Self {
        Self {
            cache: Mutex::new(HashMap::new()),
            ttl,
        }
    }

    /// 获取默认 TTL（30 秒）的缓存管理器。
    pub fn default_ttl() -> Self {
        Self::new(Duration::from_secs(30))
    }

    fn cache_key(cwd: &Path) -> PathBuf {
        if let Ok(canonical) = cwd.canonicalize() {
            return canonical;
        }
        if cwd.is_absolute() {
            return cwd.to_path_buf();
        }
        std::env::current_dir()
            .map(|current| current.join(cwd))
            .unwrap_or_else(|_| cwd.to_path_buf())
    }

    fn lock_cache(&self) -> MutexGuard<'_, HashMap<PathBuf, CacheEntry>> {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 尝试从缓存获取配置。
    ///
    /// 返回 `Some(config)` 如果缓存命中且有效，否则返回 `None`。
    pub fn get(&self, cwd: &Path) -> Option<Arc<ResolvedConfig>> {
        let key = Self::cache_key(cwd);
        let mut cache = self.lock_cache();
        if cache
            .get(&key)
            .is_some_and(|entry| entry.cached_at.elapsed() >= self.ttl)
        {
            cache.remove(&key);
        }
        cache.get(&key).map(|entry| Arc::clone(&entry.config))
    }

    /// 将配置存入缓存。
    pub fn put(&self, cwd: &Path, config: ResolvedConfig) -> Arc<ResolvedConfig> {
        let key = Self::cache_key(cwd);
        let config = Arc::new(config);
        let entry = CacheEntry {
            config: Arc::clone(&config),
            cached_at: Instant::now(),
        };
        self.lock_cache().insert(key, entry);

        config
    }

    /// 清除所有缓存。
    pub fn clear(&self) {
        self.lock_cache().clear();
    }

    /// 清除指定 CWD 的缓存。
    pub fn invalidate(&self, cwd: &Path) {
        let key = Self::cache_key(cwd);
        self.lock_cache().remove(&key);
    }

    /// 获取缓存条目数量。
    pub fn len(&self) -> usize {
        self.lock_cache().len()
    }

    /// 检查缓存是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for ConfigCache {
    fn default() -> Self {
        Self::default_ttl()
    }
}

// ============================================================================
// 全局缓存单例
// ============================================================================

use std::sync::OnceLock;

/// 全局配置缓存。
static GLOBAL_CACHE: OnceLock<Arc<ConfigCache>> = OnceLock::new();

/// 获取全局配置缓存。
pub fn global_cache() -> Arc<ConfigCache> {
    GLOBAL_CACHE
        .get_or_init(|| Arc::new(ConfigCache::default_ttl()))
        .clone()
}

/// 清除全局缓存。
pub fn clear_global_cache() {
    global_cache().clear();
    crate::loader::clear_runtime_config_cache();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Duration;

    #[test]
    fn cache_stores_and_retrieves_config() {
        let cache = ConfigCache::new(Duration::from_secs(60));
        let cwd = std::env::temp_dir();

        let config = ResolvedConfig::default();
        cache.put(&cwd, config.clone());

        assert!(cache.get(&cwd).is_some());
    }

    #[test]
    fn cache_expires_after_ttl() {
        let cache = ConfigCache::new(Duration::from_millis(10));
        let cwd = std::env::temp_dir();

        let config = ResolvedConfig::default();
        cache.put(&cwd, config);

        // 等待 TTL 过期
        std::thread::sleep(Duration::from_millis(20));

        assert!(cache.get(&cwd).is_none());
    }

    #[test]
    fn cache_different_cwd_different_entries() {
        let cache = ConfigCache::new(Duration::from_secs(60));
        let cwd1 = PathBuf::from("/tmp/path1");
        let cwd2 = PathBuf::from("/tmp/path2");

        let config1 = ResolvedConfig::default();
        let config2 = ResolvedConfig::default();

        cache.put(&cwd1, config1);
        cache.put(&cwd2, config2);

        assert!(cache.get(&cwd1).is_some());
        assert!(cache.get(&cwd2).is_some());
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn cache_invalidate_specific_cwd() {
        let cache = ConfigCache::new(Duration::from_secs(60));
        let cwd1 = PathBuf::from("/tmp/path1");
        let cwd2 = PathBuf::from("/tmp/path2");

        cache.put(&cwd1, ResolvedConfig::default());
        cache.put(&cwd2, ResolvedConfig::default());

        cache.invalidate(&cwd1);

        assert!(cache.get(&cwd1).is_none());
        assert!(cache.get(&cwd2).is_some());
    }

    #[test]
    fn global_cache_is_singleton() {
        let cache1 = global_cache();
        let cache2 = global_cache();

        // 两个引用指向同一个实例
        assert!(Arc::ptr_eq(&cache1, &cache2));
    }

    #[test]
    fn zero_ttl_never_returns_an_entry() {
        let cache = ConfigCache::new(Duration::ZERO);
        let cwd = PathBuf::from("missing-config-cache-zero-ttl");
        cache.put(&cwd, ResolvedConfig::default());
        assert!(cache.get(&cwd).is_none());
        assert!(cache.is_empty());
    }

    #[test]
    fn poisoned_cache_lock_is_recovered() {
        let cache = Arc::new(ConfigCache::new(Duration::from_secs(60)));
        let poison = Arc::clone(&cache);
        let _ = std::thread::spawn(move || {
            let _guard = poison.cache.lock().unwrap();
            panic!("poison config cache");
        })
        .join();
        let cwd = PathBuf::from("missing-config-cache-poison");
        cache.put(&cwd, ResolvedConfig::default());
        assert!(cache.get(&cwd).is_some());
    }
}
