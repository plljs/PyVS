//! Agent 记忆管理。
//!
//! 本模块对齐 TS `tools/AgentTool/agentMemory.ts` 的记忆功能。

use crate::AgentError;
use poem_i18n::{t, t_with_params};
// serde 自定义 MemoryScope 的大小写兼容序列化，保持 TS 数据格式稳定。
use serde::{Deserialize, Deserializer, Serialize, Serializer};
// BTreeMap 保证快照、列表和合并结果具有确定性顺序。
use std::collections::BTreeMap;

/// 记忆范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryScope {
    /// 用户级记忆（全局）。
    User,
    /// 项目级记忆。
    Project,
    /// 本地级记忆（不提交到 VCS）。
    Local,
}

impl MemoryScope {
    /// 返回 TS `AgentMemoryScope` 使用的小写范围文本。
    pub fn as_legacy_str(self) -> &'static str {
        match self {
            MemoryScope::User => "user",
            MemoryScope::Project => "project",
            MemoryScope::Local => "local",
        }
    }

    /// 读取旧版 Rust 的 PascalCase 和 TS 的小写范围；未知值直接拒绝，
    /// 避免把拼写错误静默映射到错误的记忆存储。
    pub fn from_legacy_str(value: &str) -> Option<Self> {
        match value {
            "user" | "User" => Some(MemoryScope::User),
            "project" | "Project" => Some(MemoryScope::Project),
            "local" | "Local" => Some(MemoryScope::Local),
            _ => None,
        }
    }
}

impl Serialize for MemoryScope {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.as_legacy_str())
    }
}

impl<'de> Deserialize<'de> for MemoryScope {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::from_legacy_str(&value).ok_or_else(|| {
            serde::de::Error::custom(t_with_params(
                "agent.unknownMemoryScope",
                &[("value", &value)],
            ))
        })
    }
}

/// 记忆条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MemoryEntry {
    /// 记忆键。
    pub key: String,
    /// 记忆值。
    pub value: String,
    /// 创建时间戳（毫秒）。
    pub created_at_ms: u64,
    /// 最后访问时间戳（毫秒）。
    pub last_accessed_ms: u64,
    /// 访问次数。
    pub access_count: u64,
    /// 标签。
    pub tags: Vec<String>,
}

/// Agent 记忆存储。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentMemory {
    /// 用户级记忆。
    pub user: BTreeMap<String, MemoryEntry>,
    /// 项目级记忆。
    pub project: BTreeMap<String, MemoryEntry>,
    /// 本地级记忆。
    pub local: BTreeMap<String, MemoryEntry>,
}

/// Agent 记忆快照。
///
/// 快照用于团队状态恢复时同步用户、项目和本地三类记忆。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentMemorySnapshot {
    /// 快照格式版本。
    pub version: u32,
    /// 记忆状态。
    pub memory: AgentMemory,
}

/// 远程记忆合并报告。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MemoryMergeReport {
    /// 新增条目数。
    pub inserted: usize,
    /// 更新条目数。
    pub updated: usize,
    /// 保留本地条目数。
    pub kept_local: usize,
}

impl AgentMemory {
    /// 创建空记忆存储。
    pub fn new() -> Self {
        Self::default()
    }

    /// 写入记忆。
    pub fn write(
        &mut self,
        scope: MemoryScope,
        key: impl Into<String>,
        value: impl Into<String>,
        now_ms: u64,
    ) {
        let key = key.into();
        let value = value.into();
        let store = match scope {
            MemoryScope::User => &mut self.user,
            MemoryScope::Project => &mut self.project,
            MemoryScope::Local => &mut self.local,
        };

        store.insert(
            key.clone(),
            MemoryEntry {
                key,
                value,
                created_at_ms: now_ms,
                last_accessed_ms: now_ms,
                access_count: 0,
                tags: Vec::new(),
            },
        );
    }

    /// 读取记忆。
    pub fn read(&mut self, scope: MemoryScope, key: &str, now_ms: u64) -> Option<&str> {
        let store = match scope {
            MemoryScope::User => &mut self.user,
            MemoryScope::Project => &mut self.project,
            MemoryScope::Local => &mut self.local,
        };

        if let Some(entry) = store.get_mut(key) {
            entry.last_accessed_ms = now_ms;
            entry.access_count += 1;
            Some(&entry.value)
        } else {
            None
        }
    }

    /// 删除记忆。
    pub fn delete(&mut self, scope: MemoryScope, key: &str) -> bool {
        let store = match scope {
            MemoryScope::User => &mut self.user,
            MemoryScope::Project => &mut self.project,
            MemoryScope::Local => &mut self.local,
        };
        store.remove(key).is_some()
    }

    /// 列出指定范围的所有记忆键。
    pub fn list_keys(&self, scope: MemoryScope) -> Vec<&str> {
        let store = match scope {
            MemoryScope::User => &self.user,
            MemoryScope::Project => &self.project,
            MemoryScope::Local => &self.local,
        };
        store.keys().map(|k| k.as_str()).collect()
    }

    /// 搜索记忆（按标签）。
    pub fn search_by_tag(&self, scope: MemoryScope, tag: &str) -> Vec<&MemoryEntry> {
        let store = match scope {
            MemoryScope::User => &self.user,
            MemoryScope::Project => &self.project,
            MemoryScope::Local => &self.local,
        };
        store
            .values()
            .filter(|e| e.tags.contains(&tag.to_string()))
            .collect()
    }

    /// 添加标签。
    pub fn add_tag(&mut self, scope: MemoryScope, key: &str, tag: impl Into<String>) -> bool {
        let store = match scope {
            MemoryScope::User => &mut self.user,
            MemoryScope::Project => &mut self.project,
            MemoryScope::Local => &mut self.local,
        };
        if let Some(entry) = store.get_mut(key) {
            let tag = tag.into();
            if !entry.tags.contains(&tag) {
                entry.tags.push(tag);
            }
            true
        } else {
            false
        }
    }

    /// 总记忆数。
    pub fn total_count(&self) -> usize {
        self.user.len() + self.project.len() + self.local.len()
    }

    /// 清空指定范围的记忆。
    pub fn clear_scope(&mut self, scope: MemoryScope) {
        let store = match scope {
            MemoryScope::User => &mut self.user,
            MemoryScope::Project => &mut self.project,
            MemoryScope::Local => &mut self.local,
        };
        store.clear();
    }

    /// 导出记忆快照。
    pub fn snapshot(&self) -> AgentMemorySnapshot {
        AgentMemorySnapshot {
            version: 1,
            memory: self.clone(),
        }
    }

    /// 从快照恢复记忆。
    pub fn from_snapshot(snapshot: AgentMemorySnapshot) -> Result<Self, AgentError> {
        if snapshot.version != 1 {
            return Err(AgentError::InvalidInput {
                reason: t_with_params(
                    "agent.unsupportedAgentMemorySnapshotVersion",
                    &[("version", &snapshot.version.to_string())],
                ),
            });
        }
        validate_memory_scope(&snapshot.memory.user)?;
        validate_memory_scope(&snapshot.memory.project)?;
        validate_memory_scope(&snapshot.memory.local)?;
        Ok(snapshot.memory)
    }

    /// 合并远程记忆。
    ///
    /// 以 key 定位条目：远端最后访问时间更新时覆盖；时间相同则比较访问次数，
    /// 只有远端访问更多才覆盖。其余冲突保留本地值，并通过报告统计三种结果。
    pub fn merge_remote(
        &mut self,
        scope: MemoryScope,
        entries: Vec<MemoryEntry>,
    ) -> MemoryMergeReport {
        let store = match scope {
            MemoryScope::User => &mut self.user,
            MemoryScope::Project => &mut self.project,
            MemoryScope::Local => &mut self.local,
        };
        let mut report = MemoryMergeReport::default();
        for entry in entries {
            match store.get(&entry.key) {
                None => {
                    store.insert(entry.key.clone(), entry);
                    report.inserted += 1;
                }
                Some(existing) if should_replace_memory(existing, &entry) => {
                    store.insert(entry.key.clone(), entry);
                    report.updated += 1;
                }
                Some(_) => {
                    report.kept_local += 1;
                }
            }
        }
        report
    }
}

fn should_replace_memory(existing: &MemoryEntry, incoming: &MemoryEntry) -> bool {
    // 时间优先；仅在时间相同的并列情况下使用访问次数打破冲突。
    incoming.last_accessed_ms > existing.last_accessed_ms
        || (incoming.last_accessed_ms == existing.last_accessed_ms
            && incoming.access_count > existing.access_count)
}

fn validate_memory_scope(entries: &BTreeMap<String, MemoryEntry>) -> Result<(), AgentError> {
    // 快照恢复前校验 map key 与条目内 key，防止数据漂移到另一条记忆。
    for (key, entry) in entries {
        if key.trim().is_empty() || entry.key.trim().is_empty() {
            return Err(AgentError::InvalidInput {
                reason: t("agent.memorySnapshotEmptyKey").to_string(),
            });
        }
        if key != &entry.key {
            return Err(AgentError::InvalidInput {
                reason: t_with_params(
                    "agent.memorySnapshotKeyMismatch",
                    &[("expected", key), ("actual", &entry.key)],
                ),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_write_and_read() {
        let mut memory = AgentMemory::new();
        memory.write(MemoryScope::Project, "key1", "value1", 1000);
        assert_eq!(
            memory.read(MemoryScope::Project, "key1", 2000),
            Some("value1")
        );
        let entry = &memory.project["key1"];
        assert_eq!(entry.access_count, 1);
        assert_eq!(entry.last_accessed_ms, 2000);
    }

    #[test]
    fn memory_scope_serializes_like_ts_and_reads_legacy_rust_values() {
        assert_eq!(
            serde_json::to_string(&MemoryScope::User).unwrap(),
            "\"user\""
        );
        assert_eq!(
            serde_json::from_str::<MemoryScope>("\"Project\"").unwrap(),
            MemoryScope::Project
        );
        assert_eq!(
            serde_json::from_str::<MemoryScope>("\"local\"").unwrap(),
            MemoryScope::Local
        );
    }

    #[test]
    fn memory_delete() {
        let mut memory = AgentMemory::new();
        memory.write(MemoryScope::User, "k", "v", 0);
        assert!(memory.delete(MemoryScope::User, "k"));
        assert_eq!(memory.read(MemoryScope::User, "k", 0), None);
    }

    #[test]
    fn memory_search_by_tag() {
        let mut memory = AgentMemory::new();
        memory.write(MemoryScope::Local, "a", "val", 0);
        memory.add_tag(MemoryScope::Local, "a", "important");
        memory.write(MemoryScope::Local, "b", "val2", 0);
        let results = memory.search_by_tag(MemoryScope::Local, "important");
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].key, "a");
    }

    #[test]
    fn memory_merge_remote() {
        let mut memory = AgentMemory::new();
        memory.write(MemoryScope::Project, "old", "val", 0);
        let report = memory.merge_remote(
            MemoryScope::Project,
            vec![MemoryEntry {
                key: "new".to_string(),
                value: "remote_val".to_string(),
                created_at_ms: 100,
                last_accessed_ms: 100,
                access_count: 0,
                tags: Vec::new(),
            }],
        );
        assert_eq!(report.inserted, 1);
        assert_eq!(memory.project.len(), 2);
    }

    #[test]
    fn memory_snapshot_json_roundtrip_restores_all_scopes() {
        let mut memory = AgentMemory::new();
        memory.write(MemoryScope::User, "global", "user value", 100);
        memory.write(MemoryScope::Project, "plan", "project value", 200);
        memory.write(MemoryScope::Local, "scratch", "local value", 300);
        memory.add_tag(MemoryScope::Project, "plan", "migration");
        assert_eq!(
            memory.read(MemoryScope::Project, "plan", 250),
            Some("project value")
        );

        let json = serde_json::to_string_pretty(&memory.snapshot()).unwrap();
        let snapshot: AgentMemorySnapshot = serde_json::from_str(&json).unwrap();
        let restored = AgentMemory::from_snapshot(snapshot).unwrap();

        assert_eq!(restored.user["global"].value, "user value");
        assert_eq!(restored.project["plan"].access_count, 1);
        assert_eq!(restored.project["plan"].tags, vec!["migration".to_string()]);
        assert_eq!(restored.local["scratch"].created_at_ms, 300);
    }

    #[test]
    fn memory_snapshot_rejects_invalid_version_and_key_mismatch() {
        let mut memory = AgentMemory::new();
        memory.write(MemoryScope::Project, "plan", "value", 100);

        let mut unsupported = memory.snapshot();
        unsupported.version = 2;
        assert!(matches!(
            AgentMemory::from_snapshot(unsupported),
            Err(AgentError::InvalidInput { .. })
        ));

        let mut mismatch = memory.snapshot();
        mismatch.memory.project.get_mut("plan").unwrap().key = "other".to_string();
        assert!(matches!(
            AgentMemory::from_snapshot(mismatch),
            Err(AgentError::InvalidInput { .. })
        ));
    }

    #[test]
    fn memory_merge_remote_uses_timestamp_and_access_count_conflict_policy() {
        let mut memory = AgentMemory::new();
        memory.write(MemoryScope::Project, "same", "local", 100);
        memory.project.get_mut("same").unwrap().last_accessed_ms = 200;
        memory.project.get_mut("same").unwrap().access_count = 3;

        let report = memory.merge_remote(
            MemoryScope::Project,
            vec![
                MemoryEntry {
                    key: "same".to_string(),
                    value: "stale remote".to_string(),
                    created_at_ms: 50,
                    last_accessed_ms: 150,
                    access_count: 99,
                    tags: vec!["remote".to_string()],
                },
                MemoryEntry {
                    key: "newer".to_string(),
                    value: "new remote".to_string(),
                    created_at_ms: 300,
                    last_accessed_ms: 300,
                    access_count: 1,
                    tags: Vec::new(),
                },
            ],
        );

        assert_eq!(report.kept_local, 1);
        assert_eq!(report.inserted, 1);
        assert_eq!(memory.project["same"].value, "local");
        assert_eq!(memory.project["newer"].value, "new remote");

        let report = memory.merge_remote(
            MemoryScope::Project,
            vec![MemoryEntry {
                key: "same".to_string(),
                value: "fresh remote".to_string(),
                created_at_ms: 50,
                last_accessed_ms: 250,
                access_count: 1,
                tags: vec!["remote".to_string()],
            }],
        );
        assert_eq!(report.updated, 1);
        assert_eq!(memory.project["same"].value, "fresh remote");
    }
}
