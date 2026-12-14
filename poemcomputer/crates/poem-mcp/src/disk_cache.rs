//! MCP 磁盘缓存接口。
//!
//! 提供持久化工具、资源和 prompt 缓存的能力。
//! 支持异步写入和读取，使用文件系统作为存储后端。

use poem_i18n::{t, t_with_params};
use std::collections::HashMap;

/// 磁盘缓存错误。
///
/// 错误码占用 poem-mcp 磁盘缓存子范围 0xP000F111–0xP000F113；
/// `error_code()` 返回稳定字符串。
#[derive(Debug)]
pub enum DiskCacheError {
    /// I/O 错误。
    Io(String),
    /// JSON 序列化失败。
    Serialization(String),
    /// 文件不存在。
    NotFound,
}

impl DiskCacheError {
    /// 返回稳定错误码；调用方应依赖该值，而不是解析展示文本。
    pub fn error_code(&self) -> &'static str {
        match self {
            DiskCacheError::Io(_) => "0xP000F111",
            DiskCacheError::Serialization(_) => "0xP000F112",
            DiskCacheError::NotFound => "0xP000F113",
        }
    }
}

impl std::fmt::Display for DiskCacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let code = self.error_code();
        match self {
            DiskCacheError::Io(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("mcp.diskCacheIoError", &[("error", msg)])
            ),
            DiskCacheError::Serialization(msg) => write!(
                f,
                "[{code}] {}",
                t_with_params("mcp.diskCacheSerializationFailed", &[("error", msg)])
            ),
            DiskCacheError::NotFound => write!(f, "[{code}] {}", t("mcp.diskCacheNotFound")),
        }
    }
}

impl std::error::Error for DiskCacheError {}

impl From<std::io::Error> for DiskCacheError {
    fn from(error: std::io::Error) -> Self {
        DiskCacheError::Io(error.to_string())
    }
}

/// 磁盘缓存配置。
#[derive(Debug, Clone)]
pub struct DiskCacheConfig {
    /// 缓存根目录。
    pub root_dir: std::path::PathBuf,
    /// 是否启用磁盘缓存。
    pub enabled: bool,
    /// 最大缓存条目数。
    pub max_entries: Option<usize>,
    /// 单个条目的最大大小（字节）。
    pub max_entry_size: usize,
}

impl Default for DiskCacheConfig {
    fn default() -> Self {
        Self {
            root_dir: poem_config::cache_migration::mcp_cache_directory(),
            enabled: true,
            max_entries: Some(1000),
            max_entry_size: 10 * 1024 * 1024, // 10MB
        }
    }
}

impl Default for InMemoryDiskCache {
    fn default() -> Self {
        Self::new(DiskCacheConfig::default())
    }
}

/// 磁盘缓存接口。
///
/// 提供异步的文件系统缓存能力，用于持久化 MCP 资源。
pub trait DiskCache: Send + Sync {
    /// 初始化缓存目录。
    ///
    /// 如果目录已存在且有效则返回 Ok，否则创建新目录。
    fn init(&self) -> Result<(), DiskCacheError>;

    /// 写入缓存条目（JSON 字符串形式）。
    ///
    /// `key` 是缓存键；`value` 是 JSON 字符串。
    /// 返回值是存储路径或错误。
    fn write_json(
        &self,
        key: &str,
        value: &str,
    ) -> Result<Option<std::path::PathBuf>, DiskCacheError>;

    /// 读取缓存条目（JSON 字符串形式）。
    ///
    /// `key` 是缓存键。
    /// 返回值是 JSON 字符串或 None（如果不存在）。
    fn read_json(&self, key: &str) -> Result<Option<String>, DiskCacheError>;

    /// 删除缓存条目。
    ///
    /// `key` 是缓存键。
    /// 返回值是是否成功删除。
    fn delete(&self, key: &str) -> Result<bool, DiskCacheError>;

    /// 检查键是否存在。
    fn exists(&self, key: &str) -> Result<bool, DiskCacheError>;

    /// 列出所有缓存键。
    fn list_keys(&self) -> Result<Vec<String>, DiskCacheError>;

    /// 获取缓存统计信息。
    fn stats(&self) -> DiskCacheStats;

    /// 清空所有缓存。
    fn clear(&self) -> Result<(), DiskCacheError>;
}

/// 磁盘缓存统计信息。
#[derive(Debug, Clone, Default)]
pub struct DiskCacheStats {
    /// 缓存条目总数。
    pub entry_count: usize,
    /// 总存储空间（字节）。
    pub total_size: u64,
    /// 可用空间（字节）。
    pub available_space: u64,
    /// 缓存目录路径。
    pub cache_path: std::path::PathBuf,
}

/// 内存中的磁盘缓存实现。
///
/// 这是一个轻量级的内存缓存实现，适合测试和小数据集。
/// 生产环境应考虑使用更高效的文件系统缓存。
pub struct InMemoryDiskCache {
    /// 内部存储。
    store: parking_lot::RwLock<HashMap<String, String>>,
    /// 配置。
    config: DiskCacheConfig,
}

impl InMemoryDiskCache {
    /// 创建新的内存缓存。
    pub fn new(config: DiskCacheConfig) -> Self {
        Self {
            store: parking_lot::RwLock::new(HashMap::new()),
            config,
        }
    }
}

impl DiskCache for InMemoryDiskCache {
    fn init(&self) -> Result<(), DiskCacheError> {
        Ok(())
    }

    fn write_json(
        &self,
        key: &str,
        value: &str,
    ) -> Result<Option<std::path::PathBuf>, DiskCacheError> {
        {
            let mut store = self.store.write();
            store.insert(key.to_string(), value.to_string());
        }
        Ok(None)
    }

    fn read_json(&self, key: &str) -> Result<Option<String>, DiskCacheError> {
        let store = self.store.read();
        Ok(store.get(key).cloned())
    }

    fn delete(&self, key: &str) -> Result<bool, DiskCacheError> {
        let mut store = self.store.write();
        Ok(store.remove(key).is_some())
    }

    fn exists(&self, key: &str) -> Result<bool, DiskCacheError> {
        let store = self.store.read();
        Ok(store.contains_key(key))
    }

    fn list_keys(&self) -> Result<Vec<String>, DiskCacheError> {
        let store = self.store.read();
        Ok(store.keys().cloned().collect())
    }

    fn stats(&self) -> DiskCacheStats {
        let store = self.store.read();
        let entry_count = store.len();
        let total_size = store.values().map(|s| s.len() as u64).sum();

        DiskCacheStats {
            entry_count,
            total_size,
            available_space: total_size,
            cache_path: self.config.root_dir.clone(),
        }
    }

    fn clear(&self) -> Result<(), DiskCacheError> {
        let mut store = self.store.write();
        store.clear();
        Ok(())
    }
}

/// 基于文件系统的磁盘缓存实现。
///
/// 使用 JSON 文件存储缓存条目，每个条目一个文件。
pub struct FileSystemDiskCache {
    /// 缓存根目录。
    cache_dir: std::path::PathBuf,
    /// 配置。
    #[allow(dead_code)]
    config: DiskCacheConfig,
}

impl FileSystemDiskCache {
    fn effective_dir(&self) -> Result<std::path::PathBuf, DiskCacheError> {
        poem_config::cache_migration::redirected_directory(&self.cache_dir)
            .map_err(DiskCacheError::Io)
    }
    fn operation_guard(
        &self,
    ) -> Result<poem_config::cache_migration::StorageIoGuard, DiskCacheError> {
        poem_config::cache_migration::storage_io_guard().map_err(DiskCacheError::Io)
    }
    /// 创建新的文件系统缓存。
    pub fn new(config: DiskCacheConfig) -> Self {
        Self {
            cache_dir: config.root_dir.clone(),
            config,
        }
    }

    /// 创建并初始化缓存目录。
    pub fn with_init(config: DiskCacheConfig) -> Result<Self, DiskCacheError> {
        let cache = Self::new(config);
        cache.init()?;
        Ok(cache)
    }

    /// 确保缓存目录存在。
    fn ensure_dir(&self) -> Result<(), DiskCacheError> {
        let directory = self.effective_dir()?;
        if !directory.exists() {
            std::fs::create_dir_all(&directory).map_err(DiskCacheError::from)?;
        }
        Ok(())
    }

    /// 生成缓存键的文件名。
    fn key_to_filename(&self, key: &str) -> String {
        format!("{}.json", key.replace('/', "_").replace("\\", "_"))
    }
}

impl DiskCache for FileSystemDiskCache {
    fn init(&self) -> Result<(), DiskCacheError> {
        let _guard = self.operation_guard()?;
        self.ensure_dir()?;
        Ok(())
    }

    fn write_json(
        &self,
        key: &str,
        value: &str,
    ) -> Result<Option<std::path::PathBuf>, DiskCacheError> {
        let _guard = self.operation_guard()?;
        self.ensure_dir()?;

        let filename = self.key_to_filename(key);
        let filepath = self.effective_dir()?.join(filename);

        std::fs::write(&filepath, value).map_err(DiskCacheError::from)?;

        Ok(Some(filepath))
    }

    fn read_json(&self, key: &str) -> Result<Option<String>, DiskCacheError> {
        let filename = self.key_to_filename(key);
        let filepath = self.effective_dir()?.join(filename);

        let filepath = if filepath.exists() {
            filepath
        } else {
            filepath.with_extension("json.json")
        };
        if !filepath.exists() {
            return Ok(None);
        }

        let content = std::fs::read_to_string(&filepath).map_err(DiskCacheError::from)?;

        Ok(Some(content))
    }

    fn delete(&self, key: &str) -> Result<bool, DiskCacheError> {
        let _guard = self.operation_guard()?;
        let path = self.effective_dir()?.join(self.key_to_filename(key));
        let mut removed = false;
        for path in [&path, &path.with_extension("json.json")] {
            if path.exists() {
                std::fs::remove_file(path).map_err(DiskCacheError::from)?;
                removed = true;
            }
        }
        Ok(removed)
    }

    fn exists(&self, key: &str) -> Result<bool, DiskCacheError> {
        let filename = self.key_to_filename(key);
        let filepath = self.effective_dir()?.join(filename);
        Ok(filepath.exists() || filepath.with_extension("json.json").exists())
    }

    fn list_keys(&self) -> Result<Vec<String>, DiskCacheError> {
        let entries = std::fs::read_dir(self.effective_dir()?).map_err(DiskCacheError::from)?;

        let keys: Vec<String> = entries
            .filter_map(|entry| {
                let entry = entry.ok()?;
                if entry.file_type().ok()?.is_file() {
                    let name = entry.file_name().into_string().ok()?;
                    if name.ends_with(".json") {
                        Some(
                            name.strip_suffix(".json.json")
                                .unwrap_or(&name[..name.len() - 5])
                                .to_string(),
                        )
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .collect();

        let mut keys = keys;
        keys.sort();
        keys.dedup();
        Ok(keys)
    }

    fn stats(&self) -> DiskCacheStats {
        let mut entry_count = 0;
        let mut total_size: u64 = 0;

        if let Ok(entries) = self
            .effective_dir()
            .and_then(|path| std::fs::read_dir(path).map_err(DiskCacheError::from))
        {
            for entry in entries.flatten() {
                if entry.file_type().ok().map(|t| t.is_file()) == Some(true) {
                    entry_count += 1;
                    if let Ok(metadata) = entry.metadata() {
                        total_size += metadata.len() as u64;
                    }
                }
            }
        }

        DiskCacheStats {
            entry_count,
            total_size,
            available_space: total_size, // 简化计算
            cache_path: self
                .effective_dir()
                .unwrap_or_else(|_| self.cache_dir.clone()),
        }
    }

    fn clear(&self) -> Result<(), DiskCacheError> {
        let _guard = self.operation_guard()?;
        let entries = std::fs::read_dir(self.effective_dir()?).map_err(DiskCacheError::from)?;

        for entry in entries.flatten() {
            if let Ok(metadata) = entry.metadata() {
                if metadata.is_file() {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_memory_cache_write_read() {
        let cache = InMemoryDiskCache::default();
        cache.init().unwrap();

        let tool_data = r#"{"name":"test","description":"test"}"#;
        cache.write_json("test_tool", tool_data).unwrap();

        let result = cache.read_json("test_tool").unwrap().unwrap();
        assert_eq!(result, tool_data);
    }

    #[test]
    fn test_memory_cache_delete() {
        let cache = InMemoryDiskCache::default();
        cache.init().unwrap();

        cache.write_json("test", r#"{"key": "value"}"#).unwrap();
        assert!(cache.delete("test").unwrap());
        assert!(!cache.exists("test").unwrap());
    }

    #[test]
    fn test_memory_cache_stats() {
        let cache = InMemoryDiskCache::default();
        cache.init().unwrap();

        cache.write_json("a", r#"{"x": 1}"#).unwrap();
        cache.write_json("b", r#"{"y": 2}"#).unwrap();

        let stats = cache.stats();
        assert_eq!(stats.entry_count, 2);
    }
}
