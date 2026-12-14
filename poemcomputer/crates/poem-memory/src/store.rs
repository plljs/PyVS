use crate::MemoryError;
use poem_i18n::t;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// 记忆条目。
///
/// 条目包含来源路径、正文、稳定指纹和元数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryEntry {
    /// 来源路径。
    pub source: PathBuf,
    /// 记忆正文。
    pub content: String,
    /// 稳定指纹。
    pub fingerprint: String,
    /// 优先级（越大越优先注入）。
    pub priority: u32,
    /// 标签。
    pub tags: Vec<String>,
    /// 创建时间（毫秒时间戳）。
    pub created_at_ms: u64,
    /// 最后访问时间（毫秒时间戳）。
    pub last_accessed_ms: Option<u64>,
}

impl MemoryEntry {
    /// 创建记忆条目。
    ///
    /// `source` 是来源路径；`content` 是正文。
    pub fn new(
        source: impl Into<PathBuf>,
        content: impl Into<String>,
    ) -> Result<Self, MemoryError> {
        let content = content.into();
        if content.trim().is_empty() {
            return Err(MemoryError::InvalidInput {
                reason: t("memory.contentCannotBeEmpty"),
            });
        }
        let fingerprint = stable_fingerprint(&content);
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        Ok(Self {
            source: source.into(),
            content,
            fingerprint,
            priority: 0,
            tags: Vec::new(),
            created_at_ms: now_ms,
            last_accessed_ms: None,
        })
    }

    /// 设置优先级。
    pub fn with_priority(mut self, priority: u32) -> Self {
        self.priority = priority;
        self
    }

    /// 设置标签。
    pub fn with_tags(mut self, tags: Vec<String>) -> Self {
        self.tags = tags;
        self
    }

    /// 是否有指定标签。
    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|t| t == tag)
    }

    /// 内容字节数。
    pub fn content_bytes(&self) -> usize {
        self.content.len()
    }

    /// 内容行数。
    pub fn content_lines(&self) -> usize {
        if self.content.is_empty() {
            0
        } else {
            self.content.lines().count()
        }
    }

    /// 触碰（更新最后访问时间）。
    pub fn touch(&mut self) {
        self.last_accessed_ms = Some(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
        );
    }
}

/// 存储驱逐策略。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoreEvictionPolicy {
    /// 最近最少使用。
    #[default]
    Lru,
    /// 最低优先级。
    LowPriority,
    /// 先进先出。
    Fifo,
    /// 不驱逐。
    None,
}

/// 存储统计。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryStats {
    /// 条目数。
    pub count: usize,
    /// 总内容字节数。
    pub total_bytes: usize,
    /// 总行数。
    pub total_lines: usize,
    /// 平均条目大小（字节）。
    pub avg_bytes: usize,
}

/// 记忆存储。
///
/// 存储按指纹保存去重后的记忆条目，支持容量管理和搜索。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MemoryStore {
    /// 条目表。
    entries: BTreeMap<String, MemoryEntry>,
    /// 最大容量（0 表示无限）。
    max_capacity: usize,
    /// 驱逐策略。
    eviction_policy: StoreEvictionPolicy,
}

impl MemoryStore {
    /// 创建空存储。
    pub fn new() -> Self {
        Self::default()
    }

    /// 创建带容量限制的存储。
    pub fn with_capacity(max_capacity: usize, policy: StoreEvictionPolicy) -> Self {
        Self {
            entries: BTreeMap::new(),
            max_capacity,
            eviction_policy: policy,
        }
    }

    /// 写入记忆。
    ///
    /// `entry` 是记忆条目；同指纹条目会被覆盖。
    pub fn insert(&mut self, entry: MemoryEntry) {
        let key = entry.fingerprint.clone();
        if !self.entries.contains_key(&key)
            && self.max_capacity > 0
            && self.entries.len() >= self.max_capacity
        {
            self.evict();
        }
        self.entries.insert(key, entry);
    }

    /// 返回全部记忆。
    ///
    /// 返回值按指纹排序，便于 golden 对照。
    pub fn entries(&self) -> Vec<MemoryEntry> {
        self.entries.values().cloned().collect()
    }

    /// 按指纹查询。
    pub fn get(&self, fingerprint: &str) -> Option<&MemoryEntry> {
        self.entries.get(fingerprint)
    }

    /// 按指纹查询并触碰。
    pub fn get_mut(&mut self, fingerprint: &str) -> Option<&mut MemoryEntry> {
        self.entries.get_mut(fingerprint)
    }

    /// 移除指定条目。
    pub fn remove(&mut self, fingerprint: &str) -> Option<MemoryEntry> {
        self.entries.remove(fingerprint)
    }

    /// 清空存储。
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// 条目数。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 按关键词搜索。
    pub fn search(&self, query: &str) -> Vec<&MemoryEntry> {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return Vec::new();
        }
        self.entries
            .values()
            .filter(|e| e.content.to_lowercase().contains(&query))
            .collect()
    }

    /// 按标签筛选。
    pub fn by_tag(&self, tag: &str) -> Vec<&MemoryEntry> {
        self.entries.values().filter(|e| e.has_tag(tag)).collect()
    }

    /// 按优先级排序后返回。
    pub fn by_priority(&self) -> Vec<&MemoryEntry> {
        let mut entries: Vec<&MemoryEntry> = self.entries.values().collect();
        entries.sort_by(|a, b| b.priority.cmp(&a.priority));
        entries
    }

    /// 统计信息。
    pub fn stats(&self) -> MemoryStats {
        let entries: Vec<&MemoryEntry> = self.entries.values().collect();
        let total_bytes: usize = entries.iter().map(|e| e.content_bytes()).sum();
        let total_lines: usize = entries.iter().map(|e| e.content_lines()).sum();
        let count = entries.len();
        MemoryStats {
            count,
            total_bytes,
            total_lines,
            avg_bytes: if count > 0 { total_bytes / count } else { 0 },
        }
    }

    /// 驱逐一个条目。
    fn evict(&mut self) {
        match self.eviction_policy {
            StoreEvictionPolicy::Lru => {
                // 找到最久未访问的
                let oldest = self
                    .entries
                    .iter()
                    .min_by_key(|(_, e)| e.last_accessed_ms.unwrap_or(e.created_at_ms))
                    .map(|(k, _)| k.clone());
                if let Some(key) = oldest {
                    self.entries.remove(&key);
                }
            }
            StoreEvictionPolicy::LowPriority => {
                let lowest = self
                    .entries
                    .iter()
                    .min_by_key(|(_, e)| e.priority)
                    .map(|(k, _)| k.clone());
                if let Some(key) = lowest {
                    self.entries.remove(&key);
                }
            }
            StoreEvictionPolicy::Fifo => {
                let oldest = self
                    .entries
                    .iter()
                    .min_by_key(|(_, e)| e.created_at_ms)
                    .map(|(k, _)| k.clone());
                if let Some(key) = oldest {
                    self.entries.remove(&key);
                }
            }
            StoreEvictionPolicy::None => {}
        }
    }
}

/// 计算稳定指纹。
pub fn stable_fingerprint(content: &str) -> String {
    let mut hash = 1469598103934665603u64;
    for byte in content.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(1099511628211);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_entry_creation() {
        let entry = MemoryEntry::new("/test", "hello world").unwrap();
        assert_eq!(entry.content, "hello world");
        assert!(!entry.fingerprint.is_empty());
        assert_eq!(entry.priority, 0);
    }

    #[test]
    fn memory_entry_empty_rejected() {
        assert!(MemoryEntry::new("/test", "").is_err());
        assert!(MemoryEntry::new("/test", "  ").is_err());
    }

    #[test]
    fn memory_entry_builder() {
        let entry = MemoryEntry::new("/test", "content")
            .unwrap()
            .with_priority(10)
            .with_tags(vec!["important".to_string()]);
        assert_eq!(entry.priority, 10);
        assert!(entry.has_tag("important"));
        assert!(!has_tag(&entry, "other"));
    }

    fn has_tag(entry: &MemoryEntry, tag: &str) -> bool {
        entry.tags.iter().any(|t| t == tag)
    }

    #[test]
    fn memory_store_capacity_eviction() {
        let mut store = MemoryStore::with_capacity(2, StoreEvictionPolicy::Fifo);
        store.insert(MemoryEntry::new("/a", "first").unwrap());
        store.insert(MemoryEntry::new("/b", "second").unwrap());
        assert_eq!(store.len(), 2);
        store.insert(MemoryEntry::new("/c", "third").unwrap());
        assert_eq!(store.len(), 2);
    }

    #[test]
    fn memory_store_search() {
        let mut store = MemoryStore::new();
        store.insert(MemoryEntry::new("/a", "rust programming").unwrap());
        store.insert(MemoryEntry::new("/b", "python scripting").unwrap());
        let results = store.search("rust");
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn memory_store_search_ignores_blank_query() {
        let mut store = MemoryStore::new();
        store.insert(MemoryEntry::new("/a", "rust programming").unwrap());

        assert!(store.search("").is_empty());
        assert!(store.search("   ").is_empty());
    }

    #[test]
    fn memory_store_by_priority() {
        let mut store = MemoryStore::new();
        store.insert(MemoryEntry::new("/a", "low").unwrap().with_priority(1));
        store.insert(MemoryEntry::new("/b", "high").unwrap().with_priority(10));
        let sorted = store.by_priority();
        assert_eq!(sorted[0].content, "high");
    }

    #[test]
    fn memory_store_stats() {
        let mut store = MemoryStore::new();
        store.insert(MemoryEntry::new("/a", "hello").unwrap());
        store.insert(MemoryEntry::new("/b", "world!").unwrap());
        let stats = store.stats();
        assert_eq!(stats.count, 2);
        assert_eq!(stats.total_bytes, 11);
    }

    #[test]
    fn stable_fingerprint_deterministic() {
        let a = stable_fingerprint("hello");
        let b = stable_fingerprint("hello");
        assert_eq!(a, b);
        let c = stable_fingerprint("world");
        assert_ne!(a, c);
    }
}
