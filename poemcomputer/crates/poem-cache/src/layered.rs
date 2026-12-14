//! 组合多个存储层的分层缓存。

use crate::error::{CacheError, CacheResult};
use crate::memory::{Cache, MemoryCache};
use crate::primitives::*;
use std::sync::Arc;

/// 组合内存和磁盘存储的多层缓存。
#[derive(Debug)]
pub struct LayeredCache {
    /// L1：内存缓存（最快）。
    l1: Arc<MemoryCache>,
    /// L2：磁盘缓存（容量更大、速度更慢）。
    l2: Option<Arc<DiskCache>>,
}

impl LayeredCache {
    /// 创建仅包含内存层的新分层缓存。
    pub fn memory_only(config: CacheConfig) -> Self {
        Self {
            l1: Arc::new(MemoryCache::new(config)),
            l2: None,
        }
    }

    /// 创建包含内存层和磁盘层的分层缓存。
    pub fn with_disk(
        memory_config: CacheConfig,
        disk_config: DiskCacheConfig,
    ) -> CacheResult<Self> {
        Ok(Self {
            l1: Arc::new(MemoryCache::new(memory_config)),
            l2: Some(Arc::new(DiskCache::new(disk_config)?)),
        })
    }

    /// 获取值，先检查 L1，再检查 L2。
    pub async fn get(&self, key: &CacheKey) -> CacheResult<Option<Vec<u8>>> {
        // 先检查 L1
        if let Some(value) = self.l1.get(key).await? {
            return Ok(Some(value));
        }

        // 如可用则检查 L2
        if let Some(ref l2) = self.l2 {
            if let Some(value) = l2.get(key).await? {
                // 提升到 L1
                if let Err(error) = self.l1.set(key.clone(), value.clone()).await {
                    tracing::warn!(%error, key = %key.as_str(), "failed to promote L2 cache hit to L1");
                }
                return Ok(Some(value));
            }
        }

        Ok(None)
    }

    /// 在两个层中设置值。
    pub async fn set(&self, key: &CacheKey, value: Vec<u8>) -> CacheResult<()> {
        if let Some(ref l2) = self.l2 {
            l2.set(key, value.clone()).await?;
        }

        self.l1.set(key.clone(), value).await?;

        Ok(())
    }

    /// 从两个层中移除值。
    pub async fn remove(&self, key: &CacheKey) -> CacheResult<()> {
        if let Some(ref l2) = self.l2 {
            l2.remove(key).await?;
        }
        self.l1.remove(key).await?;
        Ok(())
    }

    /// 获取 L1 缓存统计信息。
    pub async fn l1_stats(&self) -> CacheStats {
        self.l1.stats().await
    }

    /// 获取 L2 缓存统计信息。
    pub async fn l2_stats(&self) -> Option<CacheStats> {
        if let Some(ref l2) = self.l2 {
            Some(l2.stats().await)
        } else {
            None
        }
    }
}

/// 基于磁盘的缓存存储。
#[derive(Debug)]
pub struct DiskCache {
    /// 缓存目录。
    base_path: std::path::PathBuf,
    /// 配置。
    config: DiskCacheConfig,
    /// 串行化容量检查和文件系统变更。
    mutation_lock: tokio::sync::Mutex<()>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct DiskRecord {
    key: String,
    entry: CacheEntry<Vec<u8>>,
}

struct ProcessLock {
    path: std::path::PathBuf,
}

impl Drop for ProcessLock {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, path = %self.path.display(), "failed to release disk cache process lock");
        }
    }
}

/// 磁盘缓存配置。
#[derive(Debug, Clone)]
pub struct DiskCacheConfig {
    /// 缓存文件的基础目录。
    pub base_path: String,
    /// 磁盘最大大小（字节）。
    pub max_size_bytes: u64,
    /// 默认 TTL（秒）。
    pub default_ttl: u64,
}

impl Default for DiskCacheConfig {
    fn default() -> Self {
        Self {
            base_path: "./cache".to_string(),
            max_size_bytes: 1024 * 1024 * 1024, // 1 GB
            default_ttl: 0,
        }
    }
}

impl DiskCache {
    /// 创建新的磁盘缓存。
    pub fn new(config: DiskCacheConfig) -> CacheResult<Self> {
        let base_path = std::path::PathBuf::from(&config.base_path);

        // 如果目录不存在则创建
        if !base_path.exists() {
            std::fs::create_dir_all(&base_path).map_err(|e| CacheError::Disk(e.to_string()))?;
        }

        Ok(Self {
            base_path,
            config,
            mutation_lock: tokio::sync::Mutex::new(()),
        })
    }

    /// 获取键对应的文件路径。
    fn key_to_path(&self, key: &CacheKey) -> std::path::PathBuf {
        self.base_path
            .join(format!("{}.entry", Self::hash_key(key.as_str())))
    }

    /// 对键字符串进行哈希。
    fn hash_key(key: &str) -> String {
        use sha1::{Digest, Sha1};
        hex::encode(Sha1::digest(key.as_bytes()))
    }

    async fn acquire_process_lock(&self) -> CacheResult<ProcessLock> {
        let path = self.base_path.join(".cache.lock");
        let started_at = std::time::Instant::now();
        loop {
            match tokio::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .await
            {
                Ok(mut file) => {
                    use tokio::io::AsyncWriteExt as _;
                    let guard = ProcessLock { path: path.clone() };
                    file.write_all(format!("{}\n", std::process::id()).as_bytes())
                        .await
                        .map_err(|error| CacheError::Disk(error.to_string()))?;
                    file.sync_all()
                        .await
                        .map_err(|error| CacheError::Disk(error.to_string()))?;
                    return Ok(guard);
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = tokio::fs::metadata(&path)
                        .await
                        .ok()
                        .and_then(|metadata| metadata.modified().ok())
                        .and_then(|modified| modified.elapsed().ok())
                        .is_some_and(|age| age > std::time::Duration::from_secs(300));
                    if stale {
                        match tokio::fs::remove_file(&path).await {
                            Ok(()) => continue,
                            Err(remove_error)
                                if remove_error.kind() == std::io::ErrorKind::NotFound =>
                            {
                                continue;
                            }
                            Err(_) => {}
                        }
                    }
                    if started_at.elapsed() >= std::time::Duration::from_secs(30) {
                        return Err(CacheError::Disk(
                            "timed out waiting for disk cache process lock".to_string(),
                        ));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                Err(error) => return Err(CacheError::Disk(error.to_string())),
            }
        }
    }

    async fn read_record(&self, path: &std::path::Path) -> CacheResult<Option<DiskRecord>> {
        match tokio::fs::read(path).await {
            Ok(content) => serde_json::from_slice(&content)
                .map(Some)
                .map_err(|error| CacheError::Deserialization(error.to_string())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(CacheError::Disk(error.to_string())),
        }
    }

    /// 从磁盘获取值。
    pub async fn get(&self, key: &CacheKey) -> CacheResult<Option<Vec<u8>>> {
        let _mutation = self.mutation_lock.lock().await;
        let _process_lock = self.acquire_process_lock().await?;
        let path = self.key_to_path(key);
        let Some(record) = self.read_record(&path).await? else {
            return Ok(None);
        };
        if record.key != key.as_str() {
            return Err(CacheError::InvalidKey(
                "disk cache hash collision detected".to_string(),
            ));
        }
        if record.entry.is_expired() {
            match tokio::fs::remove_file(&path).await {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(CacheError::Disk(error.to_string())),
            }
            return Ok(None);
        }
        Ok(Some(record.entry.value))
    }

    /// 在磁盘上设置值。
    pub async fn set(&self, key: &CacheKey, value: Vec<u8>) -> CacheResult<()> {
        let _mutation = self.mutation_lock.lock().await;
        let _process_lock = self.acquire_process_lock().await?;
        let path = self.key_to_path(key);

        if value.len() as u64 > self.config.max_size_bytes {
            return Err(CacheError::CacheFull);
        }
        let current_size = self.size_unlocked().await;
        let replaced_size = tokio::fs::metadata(&path)
            .await
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        if current_size
            .saturating_sub(replaced_size)
            .saturating_add(value.len() as u64)
            > self.config.max_size_bytes
        {
            return Err(CacheError::CacheFull);
        }

        let mut entry = CacheEntry::new(value);
        if self.config.default_ttl > 0 {
            entry = entry.with_ttl(self.config.default_ttl);
        }
        let record = serde_json::to_vec(&DiskRecord {
            key: key.as_str().to_string(),
            entry,
        })
        .map_err(|error| CacheError::Serialization(error.to_string()))?;
        let temp_path = self
            .base_path
            .join(format!(".{}.tmp", uuid::Uuid::now_v7()));
        let write_result = async {
            use tokio::io::AsyncWriteExt as _;
            let mut file = tokio::fs::File::create(&temp_path)
                .await
                .map_err(|error| CacheError::Disk(error.to_string()))?;
            file.write_all(&record)
                .await
                .map_err(|error| CacheError::Disk(error.to_string()))?;
            file.sync_all()
                .await
                .map_err(|error| CacheError::Disk(error.to_string()))?;
            drop(file);
            tokio::fs::rename(&temp_path, &path)
                .await
                .map_err(|error| CacheError::Disk(error.to_string()))
        }
        .await;
        if write_result.is_err() {
            let _ = tokio::fs::remove_file(&temp_path).await;
        }
        write_result?;

        Ok(())
    }

    /// 从磁盘移除值。
    pub async fn remove(&self, key: &CacheKey) -> CacheResult<()> {
        let _mutation = self.mutation_lock.lock().await;
        let _process_lock = self.acquire_process_lock().await?;
        let path = self.key_to_path(key);
        if let Err(error) = tokio::fs::remove_file(&path).await {
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(CacheError::Disk(error.to_string()));
            }
        }
        Ok(())
    }

    /// 获取缓存统计信息。
    ///
    /// 通过扫描缓存目录计算实时统计信息。
    pub async fn stats(&self) -> CacheStats {
        let mut stats = CacheStats::default();
        let mut total_size = 0u64;

        // 扫描缓存目录
        let entries = match tokio::fs::read_dir(&self.base_path).await {
            Ok(entries) => entries,
            Err(_) => return stats,
        };

        use futures::StreamExt;
        let mut entries = tokio_stream::wrappers::ReadDirStream::new(entries);

        while let Some(entry) = entries.next().await {
            if let Ok(entry) = entry {
                let path = entry.path();

                if path
                    .extension()
                    .is_none_or(|extension| extension != "entry")
                {
                    continue;
                }
                if let Ok(Some(record)) = self.read_record(&path).await {
                    stats.entries = stats.entries.saturating_add(1);
                    total_size = total_size.saturating_add(record.entry.value.len() as u64);
                }
            }
        }

        stats.size_bytes = total_size;

        stats
    }

    /// 清理过期条目。
    pub async fn cleanup_expired(&self) -> CacheResult<usize> {
        let _mutation = self.mutation_lock.lock().await;
        let _process_lock = self.acquire_process_lock().await?;
        let mut removed = 0usize;

        let entries = tokio::fs::read_dir(&self.base_path)
            .await
            .map_err(|e| CacheError::Disk(e.to_string()))?;

        use futures::StreamExt;
        let mut entries = tokio_stream::wrappers::ReadDirStream::new(entries);

        while let Some(entry) = entries.next().await {
            if let Ok(entry) = entry {
                let path = entry.path();

                if path
                    .extension()
                    .is_some_and(|extension| extension == "entry")
                    && let Some(record) = self.read_record(&path).await?
                    && record.entry.is_expired()
                {
                    match tokio::fs::remove_file(&path).await {
                        Ok(()) => removed = removed.saturating_add(1),
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(CacheError::Disk(error.to_string())),
                    }
                }
            }
        }

        Ok(removed)
    }

    /// 清除所有缓存条目。
    pub async fn clear(&self) -> CacheResult<()> {
        let _mutation = self.mutation_lock.lock().await;
        let _process_lock = self.acquire_process_lock().await?;
        let entries = tokio::fs::read_dir(&self.base_path)
            .await
            .map_err(|e| CacheError::Disk(e.to_string()))?;

        use futures::StreamExt;
        let mut entries = tokio_stream::wrappers::ReadDirStream::new(entries);

        while let Some(entry) = entries.next().await {
            if let Ok(entry) = entry {
                let path = entry.path();
                if path
                    .extension()
                    .is_some_and(|extension| extension == "entry")
                {
                    match tokio::fs::remove_file(path).await {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(CacheError::Disk(error.to_string())),
                    }
                }
            }
        }

        Ok(())
    }

    /// 获取缓存大小（字节）。
    pub async fn size(&self) -> u64 {
        self.size_unlocked().await
    }

    /// 检查缓存是否在大小限制内。
    pub async fn is_within_limits(&self) -> bool {
        let size = self.size().await;
        size <= self.config.max_size_bytes
    }

    async fn size_unlocked(&self) -> u64 {
        self.stats().await.size_bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_layered_cache() {
        let cache = LayeredCache::memory_only(CacheConfig::default());

        let key = CacheKey::new("test");
        cache.set(&key, b"value".to_vec()).await.unwrap();

        let value = cache.get(&key).await.unwrap();
        assert_eq!(value, Some(b"value".to_vec()));
    }

    #[tokio::test]
    async fn disk_cache_zero_ttl_does_not_expire() {
        let root = tempdir().unwrap();
        let cache = DiskCache::new(DiskCacheConfig {
            base_path: root.path().to_string_lossy().into_owned(),
            max_size_bytes: 1024,
            default_ttl: 0,
        })
        .unwrap();
        let key = CacheKey::new("persistent");
        cache.set(&key, b"value".to_vec()).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
        assert_eq!(cache.get(&key).await.unwrap(), Some(b"value".to_vec()));
    }

    #[tokio::test]
    async fn disk_cache_enforces_capacity_for_insert_and_replacement() {
        let root = tempdir().unwrap();
        let cache = DiskCache::new(DiskCacheConfig {
            base_path: root.path().to_string_lossy().into_owned(),
            max_size_bytes: 5,
            default_ttl: 0,
        })
        .unwrap();
        let first = CacheKey::new("first");
        cache.set(&first, b"1234".to_vec()).await.unwrap();
        assert!(matches!(
            cache.set(&CacheKey::new("second"), b"12".to_vec()).await,
            Err(CacheError::CacheFull)
        ));
        cache.set(&first, b"12345".to_vec()).await.unwrap();
        assert_eq!(cache.size().await, 5);
        assert!(cache.is_within_limits().await);
    }

    #[tokio::test]
    async fn disk_cache_rejects_record_whose_original_key_does_not_match_hash_path() {
        let root = tempdir().unwrap();
        let cache = DiskCache::new(DiskCacheConfig {
            base_path: root.path().to_string_lossy().into_owned(),
            max_size_bytes: 1024,
            default_ttl: 0,
        })
        .unwrap();
        let key = CacheKey::new("expected");
        cache.set(&key, b"value".to_vec()).await.unwrap();
        let path = cache.key_to_path(&key);
        let mut record: DiskRecord =
            serde_json::from_slice(&tokio::fs::read(&path).await.unwrap()).unwrap();
        record.key = "collision".to_string();
        tokio::fs::write(&path, serde_json::to_vec(&record).unwrap())
            .await
            .unwrap();

        assert!(matches!(
            cache.get(&key).await,
            Err(CacheError::InvalidKey(_))
        ));
    }

    #[tokio::test]
    async fn independent_disk_cache_instances_serialize_capacity_updates() {
        let root = tempdir().unwrap();
        let config = DiskCacheConfig {
            base_path: root.path().to_string_lossy().into_owned(),
            max_size_bytes: 5,
            default_ttl: 0,
        };
        let first = DiskCache::new(config.clone()).unwrap();
        let second = DiskCache::new(config).unwrap();
        let left_key = CacheKey::new("left");
        let right_key = CacheKey::new("right");

        let (left, right) = tokio::join!(
            first.set(&left_key, vec![1; 4]),
            second.set(&right_key, vec![2; 4])
        );

        assert_eq!(usize::from(left.is_ok()) + usize::from(right.is_ok()), 1);
        assert!(first.size().await <= 5);
        assert!(
            root.path()
                .read_dir()
                .unwrap()
                .filter_map(Result::ok)
                .all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp"))
        );
    }
}
