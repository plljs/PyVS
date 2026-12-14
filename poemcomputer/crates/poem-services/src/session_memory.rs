//! 会话记忆服务。
//!
//! 本模块对齐 TS `services/SessionMemory/`，提供会话记忆功能。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ─── Memory Types ────────────────────────────────────────────────────────────

/// 记忆来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum MemorySource {
    /// 用户输入。
    UserInput,
    /// AI 提取。
    AiExtracted,
    /// 系统推断。
    SystemInferred,
    /// 手动添加。
    Manual,
}

/// 记忆重要性。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum MemoryImportance {
    /// 低重要性。
    Low,
    /// 中等重要性。
    Medium,
    /// 高重要性。
    High,
    /// 关键。
    Critical,
}

// ─── Memory Entry ────────────────────────────────────────────────────────────

/// 会话记忆条目。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMemoryEntry {
    /// 键。
    pub key: String,
    /// 值。
    pub value: String,
    /// 来源。
    pub source: MemorySource,
    /// 重要性。
    pub importance: MemoryImportance,
    /// 时间戳。
    pub timestamp: chrono::DateTime<chrono::Utc>,
    /// 过期时间（可选）。
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
    /// 访问次数。
    pub access_count: u32,
    /// 标签。
    pub tags: Vec<String>,
    /// 元数据。
    pub metadata: HashMap<String, String>,
}

impl SessionMemoryEntry {
    /// 是否已过期。
    pub fn is_expired(&self) -> bool {
        if let Some(expires) = self.expires_at {
            chrono::Utc::now() > expires
        } else {
            false
        }
    }

    /// 记录访问。
    pub fn record_access(&mut self) {
        self.access_count += 1;
    }
}

// ─── Memory Config ───────────────────────────────────────────────────────────

/// 会话记忆配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMemoryConfig {
    /// 是否启用。
    pub enabled: bool,
    /// 最大条目数。
    pub max_entries: usize,
    /// 是否自动提取。
    pub auto_extract: bool,
    /// 默认 TTL（秒）。
    pub default_ttl_secs: Option<u64>,
    /// 最大键长度。
    pub max_key_length: usize,
    /// 最大值长度。
    pub max_value_length: usize,
}

impl Default for SessionMemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_entries: 100,
            auto_extract: true,
            default_ttl_secs: None,
            max_key_length: 256,
            max_value_length: 10_000,
        }
    }
}

// ─── Memory Search ───────────────────────────────────────────────────────────

/// 搜索结果。
#[derive(Debug, Clone)]
pub struct MemorySearchResult<'a> {
    /// 匹配的条目。
    pub entry: &'a SessionMemoryEntry,
    /// 相关性分数。
    pub relevance: f64,
}

// ─── Session Memory Service ──────────────────────────────────────────────────

/// 会话记忆服务。
#[derive(Debug)]
pub struct SessionMemoryService {
    /// 配置。
    config: SessionMemoryConfig,
    /// 记忆条目（按键索引）。
    entries: HashMap<String, SessionMemoryEntry>,
    /// 插入顺序。
    insertion_order: Vec<String>,
}

impl SessionMemoryService {
    /// 创建会话记忆服务。
    pub fn new(config: SessionMemoryConfig) -> Self {
        Self {
            config,
            entries: HashMap::new(),
            insertion_order: Vec::new(),
        }
    }

    /// 添加记忆条目。
    pub fn add_entry(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
        source: MemorySource,
    ) -> bool {
        let key = key.into();
        let value = value.into();

        if !self.config.enabled {
            return false;
        }
        if key.trim().is_empty()
            || value.trim().is_empty()
            || key.len() > self.config.max_key_length
            || value.len() > self.config.max_value_length
        {
            return false;
        }

        // 如果已存在，更新
        if let Some(entry) = self.entries.get_mut(&key) {
            // Refreshing a key must also refresh its TTL and recency.  Keeping
            // the original expiry caused renewed cross-turn memories to vanish.
            entry.value = value;
            entry.source = source;
            entry.timestamp = chrono::Utc::now();
            entry.expires_at = self
                .config
                .default_ttl_secs
                .map(|ttl| chrono::Utc::now() + chrono::Duration::seconds(ttl as i64));
            self.insertion_order.retain(|k| k != &key);
            self.insertion_order.push(key);
            return true;
        }

        // 淘汰旧条目
        while self.entries.len() >= self.config.max_entries {
            if let Some(oldest_key) = self.insertion_order.first().cloned() {
                self.entries.remove(&oldest_key);
                self.insertion_order.remove(0);
            } else {
                break;
            }
        }

        let expires_at = self
            .config
            .default_ttl_secs
            .map(|ttl| chrono::Utc::now() + chrono::Duration::seconds(ttl as i64));

        self.entries.insert(
            key.clone(),
            SessionMemoryEntry {
                key: key.clone(),
                value,
                source,
                importance: MemoryImportance::Medium,
                timestamp: chrono::Utc::now(),
                expires_at,
                access_count: 0,
                tags: Vec::new(),
                metadata: HashMap::new(),
            },
        );
        self.insertion_order.push(key);
        true
    }

    /// 添加带元数据的条目。
    pub fn add_entry_detailed(&mut self, entry: SessionMemoryEntry) -> bool {
        if !self.config.enabled {
            return false;
        }
        let key = entry.key.clone();
        if key.is_empty()
            || key.len() > self.config.max_key_length
            || entry.value.len() > self.config.max_value_length
            || entry.is_expired()
        {
            return false;
        }
        let replacing = self.entries.contains_key(&key);
        if !replacing
            && self.entries.len() >= self.config.max_entries
            && let Some(oldest_key) = self.insertion_order.first().cloned()
        {
            self.entries.remove(&oldest_key);
            self.insertion_order.remove(0);
        }
        self.insertion_order.retain(|k| k != &key);
        self.insertion_order.push(key.clone());
        self.entries.insert(key, entry);
        true
    }

    /// 获取记忆条目。
    pub fn get_entry(&mut self, key: &str) -> Option<&SessionMemoryEntry> {
        // 先检查是否过期
        let is_expired = self.entries.get(key).is_some_and(|e| e.is_expired());
        if is_expired {
            self.entries.remove(key);
            self.insertion_order.retain(|k| k != key);
            return None;
        }
        // 然后更新访问计数
        if let Some(entry) = self.entries.get_mut(key) {
            entry.record_access();
            Some(entry)
        } else {
            None
        }
    }

    /// 获取条目（不更新访问计数）。
    pub fn peek_entry(&self, key: &str) -> Option<&SessionMemoryEntry> {
        self.entries.get(key).filter(|e| !e.is_expired())
    }

    /// 删除条目。
    pub fn remove_entry(&mut self, key: &str) -> bool {
        if self.entries.remove(key).is_some() {
            self.insertion_order.retain(|k| k != key);
            true
        } else {
            false
        }
    }

    /// 搜索记忆。
    pub fn search(&self, query: &str) -> Vec<MemorySearchResult<'_>> {
        let query_lower = query.trim().to_lowercase();
        if query_lower.is_empty() {
            return Vec::new();
        }
        let mut results: Vec<MemorySearchResult> = self
            .entries
            .values()
            .filter(|e| !e.is_expired())
            .filter_map(|entry| {
                let key_lower = entry.key.to_lowercase();
                let value_lower = entry.value.to_lowercase();

                let mut relevance = 0.0;

                // 键完全匹配
                if key_lower == query_lower {
                    relevance += 1.0;
                }
                // 键包含查询
                else if key_lower.contains(&query_lower) {
                    relevance += 0.7;
                }

                // 值包含查询
                if value_lower.contains(&query_lower) {
                    relevance += 0.5;
                }

                // 标签匹配
                for tag in &entry.tags {
                    if tag.to_lowercase().contains(&query_lower) {
                        relevance += 0.3;
                    }
                }

                // 重要性加权
                relevance *= match entry.importance {
                    MemoryImportance::Critical => 2.0,
                    MemoryImportance::High => 1.5,
                    MemoryImportance::Medium => 1.0,
                    MemoryImportance::Low => 0.5,
                };

                if relevance > 0.0 {
                    Some(MemorySearchResult { entry, relevance })
                } else {
                    None
                }
            })
            .collect();

        results.sort_by(|a, b| {
            b.relevance
                .partial_cmp(&a.relevance)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results
    }

    /// 获取所有条目。
    pub fn entries(&self) -> Vec<&SessionMemoryEntry> {
        self.entries.values().filter(|e| !e.is_expired()).collect()
    }

    /// 获取条目数。
    pub fn len(&self) -> usize {
        self.entries.values().filter(|e| !e.is_expired()).count()
    }

    /// 是否为空。
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 清空记忆。
    pub fn clear(&mut self) {
        self.entries.clear();
        self.insertion_order.clear();
    }

    /// 清理过期条目。
    pub fn cleanup_expired(&mut self) -> usize {
        let expired_keys: Vec<String> = self
            .entries
            .iter()
            .filter(|(_, e)| e.is_expired())
            .map(|(k, _)| k.clone())
            .collect();

        let count = expired_keys.len();
        for key in &expired_keys {
            self.entries.remove(key);
            self.insertion_order.retain(|k| k != key);
        }
        count
    }

    /// 导出为 JSON。
    pub fn export_json(&self) -> String {
        let entries: Vec<&SessionMemoryEntry> = self.entries.values().collect();
        serde_json::to_string(&entries).unwrap_or_else(|_| "[]".to_string())
    }

    /// 从 JSON 导入。
    pub fn import_json(&mut self, json: &str) -> Result<usize, serde_json::Error> {
        let entries: Vec<SessionMemoryEntry> = serde_json::from_str(json)?;
        let count = entries.len();
        for entry in entries {
            self.add_entry_detailed(entry);
        }
        Ok(count)
    }

    /// 按标签筛选。
    pub fn by_tag(&self, tag: &str) -> Vec<&SessionMemoryEntry> {
        self.entries
            .values()
            .filter(|e| !e.is_expired() && e.tags.iter().any(|t| t == tag))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_service() -> SessionMemoryService {
        SessionMemoryService::new(SessionMemoryConfig::default())
    }

    #[test]
    fn add_and_get_entry() {
        let mut service = default_service();
        service.add_entry("key1", "value1", MemorySource::UserInput);
        let entry = service.get_entry("key1").unwrap();
        assert_eq!(entry.value, "value1");
    }

    #[test]
    fn update_existing_entry() {
        let mut service = default_service();
        service.add_entry("key1", "value1", MemorySource::UserInput);
        service.add_entry("key1", "value2", MemorySource::UserInput);
        let entry = service.get_entry("key1").unwrap();
        assert_eq!(entry.value, "value2");
    }

    #[test]
    fn max_entries_eviction() {
        let config = SessionMemoryConfig {
            max_entries: 3,
            ..Default::default()
        };
        let mut service = SessionMemoryService::new(config);
        service.add_entry("k1", "v1", MemorySource::UserInput);
        service.add_entry("k2", "v2", MemorySource::UserInput);
        service.add_entry("k3", "v3", MemorySource::UserInput);
        service.add_entry("k4", "v4", MemorySource::UserInput);
        assert_eq!(service.len(), 3);
        assert!(service.get_entry("k1").is_none());
    }

    #[test]
    fn search_by_key() {
        let mut service = default_service();
        service.add_entry("user_preference_theme", "dark", MemorySource::UserInput);
        service.add_entry("project_name", "PoemAI", MemorySource::SystemInferred);
        let results = service.search("theme");
        assert!(!results.is_empty());
        assert!(results[0].entry.key.contains("theme"));
    }

    #[test]
    fn search_by_value() {
        let mut service = default_service();
        service.add_entry("config", "use dark mode", MemorySource::UserInput);
        let results = service.search("dark");
        assert!(!results.is_empty());
    }

    #[test]
    fn search_ignores_blank_query() {
        let mut service = default_service();
        service.add_entry("config", "use dark mode", MemorySource::UserInput);

        assert!(service.search("").is_empty());
        assert!(service.search("   ").is_empty());
    }

    #[test]
    fn remove_entry() {
        let mut service = default_service();
        service.add_entry("key1", "value1", MemorySource::UserInput);
        assert!(service.remove_entry("key1"));
        assert!(service.get_entry("key1").is_none());
    }

    #[test]
    fn ttl_expiration() {
        let config = SessionMemoryConfig {
            default_ttl_secs: Some(0), // 立即过期
            ..Default::default()
        };
        let mut service = SessionMemoryService::new(config);
        service.add_entry("key1", "value1", MemorySource::UserInput);
        // 条目应该已过期
        assert!(service.get_entry("key1").is_none());
    }

    #[test]
    fn cleanup_expired() {
        let config = SessionMemoryConfig {
            default_ttl_secs: Some(0),
            ..Default::default()
        };
        let mut service = SessionMemoryService::new(config);
        service.add_entry("k1", "v1", MemorySource::UserInput);
        service.add_entry("k2", "v2", MemorySource::UserInput);
        let cleaned = service.cleanup_expired();
        assert_eq!(cleaned, 2);
        assert!(service.is_empty());
    }

    #[test]
    fn search_by_tag() {
        let mut service = default_service();
        let entry = SessionMemoryEntry {
            key: "key1".to_string(),
            value: "value1".to_string(),
            source: MemorySource::UserInput,
            importance: MemoryImportance::Medium,
            timestamp: chrono::Utc::now(),
            expires_at: None,
            access_count: 0,
            tags: vec!["important".to_string()],
            metadata: HashMap::new(),
        };
        service.add_entry_detailed(entry);
        let results = service.by_tag("important");
        assert_eq!(results.len(), 1);
    }

    #[test]
    fn export_import_json() {
        let mut service = default_service();
        service.add_entry("key1", "value1", MemorySource::UserInput);
        let json = service.export_json();

        let mut service2 = default_service();
        let count = service2.import_json(&json).unwrap();
        assert_eq!(count, 1);
        assert!(service2.get_entry("key1").is_some());
    }

    #[test]
    fn access_count_tracking() {
        let mut service = default_service();
        service.add_entry("key1", "value1", MemorySource::UserInput);
        service.get_entry("key1");
        service.get_entry("key1");
        let entry = service.get_entry("key1").unwrap();
        assert_eq!(entry.access_count, 3); // including this access
    }

    #[test]
    fn disabled_service_rejects() {
        let config = SessionMemoryConfig {
            enabled: false,
            ..Default::default()
        };
        let mut service = SessionMemoryService::new(config);
        assert!(!service.add_entry("key1", "value1", MemorySource::UserInput));
    }
}
