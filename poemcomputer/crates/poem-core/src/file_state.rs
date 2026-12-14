//! PoemAI 文件状态缓存模块。
//!
//! 提供文件状态缓存功能，用于变更检测和避免重复stat调用。
//!
//! 文件名称：file_state.rs
//! 作者：JensenLi
//! 时间：2026/6

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 文件状态结构体。
///
/// 保存文件的元数据快照，用于变更检测。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileState {
    /// 文件路径。
    pub path: PathBuf,
    /// 文件大小（字节）。
    pub size: u64,
    /// 最后修改时间戳（秒）。
    pub modified_epoch: u64,
    /// 内容指纹（可选）。
    pub fingerprint: Option<String>,
}

impl FileState {
    /// 创建文件状态。
    ///
    /// # 参数
    /// - `path`: 文件路径
    /// - `size`: 文件大小
    /// - `modified_epoch`: 最后修改时间戳
    ///
    /// # 返回值
    /// 返回FileState实例
    pub fn new(path: impl Into<PathBuf>, size: u64, modified_epoch: u64) -> Self {
        Self {
            path: path.into(),
            size,
            modified_epoch,
            fingerprint: None,
        }
    }

    /// 设置内容指纹。
    ///
    /// # 参数
    /// - `self`: 文件状态对象
    /// - `fingerprint`: 内容指纹字符串
    ///
    /// # 返回值
    /// 返回带有指纹的FileState对象
    pub fn with_fingerprint(mut self, fingerprint: impl Into<String>) -> Self {
        self.fingerprint = Some(fingerprint.into());
        self
    }
}

/// 文件状态缓存结构体（LRU）。
///
/// 缓存文件状态用于变更检测，避免重复 stat 调用。
/// 使用访问顺序队列实现真正的 LRU 驱逐策略。
#[derive(Debug, Clone)]
pub struct FileStateCache {
    /// 缓存条目映射表。
    entries: HashMap<PathBuf, FileState>,
    /// 最大缓存条目数。
    max_entries: usize,
    /// 访问顺序队列（队尾为最近访问）。
    access_order: VecDeque<PathBuf>,
}

impl FileStateCache {
    /// 创建文件状态缓存。
    ///
    /// # 参数
    /// - `max_entries`: 最大缓存条目数
    ///
    /// # 返回值
    /// 返回FileStateCache实例
    pub fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries,
            access_order: VecDeque::new(),
        }
    }

    /// 创建默认缓存（1000 条目）。
    ///
    /// # 返回值
    /// 返回默认配置的FileStateCache实例
    pub fn default_cache() -> Self {
        Self::new(1000)
    }

    /// 插入文件状态。
    ///
    /// # 参数
    /// - `self`: 缓存对象
    /// - `state`: 文件状态
    ///
    /// # 功能说明
    /// 如果缓存已满，驱逐最久未访问的条目。
    pub fn insert(&mut self, state: FileState) {
        let path = state.path.clone();

        // 如果已存在，先从访问队列中移除旧位置
        if self.entries.contains_key(&path) {
            self.access_order.retain(|p| p != &path);
        } else if self.entries.len() >= self.max_entries {
            // 缓存已满，驱逐最久未访问的条目
            self.evict_oldest();
        }

        // 插入新条目
        self.entries.insert(path.clone(), state);
        self.access_order.push_back(path);
    }

    /// 获取文件状态（更新访问顺序）。
    pub fn get(&mut self, path: &Path) -> Option<&FileState> {
        if self.entries.contains_key(path) {
            // 更新访问顺序：移到队尾表示最近访问
            self.access_order.retain(|p| p != path);
            self.access_order.push_back(path.to_path_buf());
        }
        self.entries.get(path)
    }

    /// 获取文件状态（不更新访问顺序）。
    pub fn peek(&self, path: &Path) -> Option<&FileState> {
        self.entries.get(path)
    }

    /// 检查文件是否已变更。
    ///
    /// 返回 `true` 如果文件已变更或不在缓存中。
    pub fn is_changed(&self, path: &Path, current_size: u64, current_modified: u64) -> bool {
        match self.entries.get(path) {
            Some(cached) => {
                cached.size != current_size || cached.modified_epoch != current_modified
            }
            None => true,
        }
    }

    /// 移除文件状态。
    pub fn remove(&mut self, path: &Path) -> Option<FileState> {
        self.access_order.retain(|p| p != path);
        self.entries.remove(path)
    }

    /// 清空缓存。
    pub fn clear(&mut self) {
        self.entries.clear();
        self.access_order.clear();
    }

    /// 返回缓存条目数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 判断缓存是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 克隆缓存（用于 subagent 上下文）。
    pub fn clone_cache(&self) -> Self {
        Self {
            entries: self.entries.clone(),
            max_entries: self.max_entries,
            access_order: self.access_order.clone(),
        }
    }

    /// 驱逐最久未访问的条目。
    ///
    /// 从访问顺序队列头部移除最旧的条目。
    fn evict_oldest(&mut self) {
        if let Some(oldest_key) = self.access_order.pop_front() {
            self.entries.remove(&oldest_key);
        }
    }
}

/// 从文件系统读取文件状态。
pub fn read_file_state(path: &Path) -> Option<FileState> {
    let metadata = std::fs::metadata(path).ok()?;
    let size = metadata.len();
    let modified = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    Some(FileState::new(path, size, modified))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_insert_and_get() {
        let mut cache = FileStateCache::new(10);
        let state = FileState::new("/test/file.txt", 100, 1000);
        cache.insert(state.clone());
        assert_eq!(cache.peek(Path::new("/test/file.txt")), Some(&state));
        // get 更新访问顺序
        let got = cache.get(Path::new("/test/file.txt"));
        assert_eq!(got, Some(&state));
    }

    #[test]
    fn cache_eviction() {
        let mut cache = FileStateCache::new(2);
        cache.insert(FileState::new("/a", 1, 1));
        cache.insert(FileState::new("/b", 2, 2));
        cache.insert(FileState::new("/c", 3, 3));
        assert!(cache.len() <= 2);
    }

    #[test]
    fn cache_is_changed() {
        let mut cache = FileStateCache::new(10);
        cache.insert(FileState::new("/test", 100, 1000));
        assert!(!cache.is_changed(Path::new("/test"), 100, 1000));
        assert!(cache.is_changed(Path::new("/test"), 200, 1000));
        assert!(cache.is_changed(Path::new("/unknown"), 100, 1000));
    }

    #[test]
    fn cache_clone() {
        let mut cache = FileStateCache::new(10);
        cache.insert(FileState::new("/test", 100, 1000));
        let cloned = cache.clone_cache();
        assert_eq!(cloned.len(), 1);
    }
}
