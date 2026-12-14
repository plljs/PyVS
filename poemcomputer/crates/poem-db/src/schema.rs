//! SQLite schema 定义与迁移。

/// 当前 schema 版本。
pub const SCHEMA_VERSION: i64 = 2;

/// 创建所有表。
pub const CREATE_TABLES: &str = r#"
-- Threads table (session metadata)
CREATE TABLE IF NOT EXISTS threads (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    working_dir TEXT NOT NULL,
    model TEXT,
    status TEXT NOT NULL DEFAULT 'active',
    message_count INTEGER NOT NULL DEFAULT 0,
    goal_id TEXT,
    parent_thread_id TEXT,
    metadata_json TEXT
);

-- Goals table (goal tracking)
CREATE TABLE IF NOT EXISTS goals (
    id TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    description TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    progress REAL NOT NULL DEFAULT 0.0,
    parent_goal_id TEXT,
    sub_goals_json TEXT
);

-- Memories table (agent memory)
CREATE TABLE IF NOT EXISTS memories (
    id TEXT PRIMARY KEY NOT NULL,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    scope TEXT NOT NULL DEFAULT 'project',
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}',
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL DEFAULT 0,
    accessed_at INTEGER,
    expires_at INTEGER,
    source TEXT NOT NULL DEFAULT 'conversation',
    workspace_id TEXT NOT NULL DEFAULT '',
    owner_user_id TEXT,
    owner_agent_id TEXT,
    deleted_at INTEGER,
    deleted_by TEXT,
    deletion_reason TEXT,
    embedding_model TEXT,
    embedding_version TEXT,
    embedding_dimension INTEGER,
    embedding_normalized INTEGER NOT NULL DEFAULT 0
);

-- Session events table (event log)
CREATE TABLE IF NOT EXISTS memory_edges (
    source_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    target_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,
    relation TEXT NOT NULL CHECK(relation IN ('RELATED', 'PARENT', 'MATERIAL', 'SUMMARY', 'FOLLOWING', 'PRECEDING', 'MERGED_TO')),
    PRIMARY KEY(source_id, target_id, relation)
);
CREATE INDEX IF NOT EXISTS idx_memory_edges_target ON memory_edges(target_id, relation);

-- Session events table (event log)
CREATE TABLE IF NOT EXISTS session_events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id TEXT NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    content TEXT NOT NULL,
    timestamp INTEGER NOT NULL
);

-- Metrics table (performance metrics)
CREATE TABLE IF NOT EXISTS metrics (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    thread_id TEXT REFERENCES threads(id) ON DELETE SET NULL,
    metric_type TEXT NOT NULL,
    value REAL NOT NULL,
    timestamp INTEGER NOT NULL
);

-- Schema version table
CREATE TABLE IF NOT EXISTS schema_version (
    version INTEGER PRIMARY KEY,
    applied_at INTEGER NOT NULL
);
"#;

/// 创建索引以提升查询性能。
pub const CREATE_INDEXES: &str = r#"
-- Thread indexes
CREATE INDEX IF NOT EXISTS idx_threads_created ON threads(created_at);
CREATE INDEX IF NOT EXISTS idx_threads_updated ON threads(updated_at);
CREATE INDEX IF NOT EXISTS idx_threads_status ON threads(status);
CREATE INDEX IF NOT EXISTS idx_threads_working_dir ON threads(working_dir);

-- Goal indexes
CREATE INDEX IF NOT EXISTS idx_goals_thread ON goals(thread_id);
CREATE INDEX IF NOT EXISTS idx_goals_status ON goals(status);
CREATE INDEX IF NOT EXISTS idx_goals_parent ON goals(parent_goal_id);

-- Memory indexes
CREATE INDEX IF NOT EXISTS idx_memories_thread ON memories(thread_id);
CREATE INDEX IF NOT EXISTS idx_memories_scope ON memories(scope);
CREATE INDEX IF NOT EXISTS idx_memories_key ON memories(key);
CREATE INDEX IF NOT EXISTS idx_memories_expires ON memories(expires_at);
CREATE INDEX IF NOT EXISTS idx_memories_workspace ON memories(workspace_id);
CREATE INDEX IF NOT EXISTS idx_memories_deleted ON memories(deleted_at);
CREATE INDEX IF NOT EXISTS idx_memories_acl ON memories(owner_user_id, owner_agent_id);
CREATE INDEX IF NOT EXISTS idx_memories_feedback_task ON memories(source, json_extract(metadata_json, '$.feedback_task_id')) WHERE deleted_at IS NULL;

-- Event indexes
CREATE INDEX IF NOT EXISTS idx_events_thread ON session_events(thread_id);
CREATE INDEX IF NOT EXISTS idx_events_timestamp ON session_events(timestamp);
CREATE INDEX IF NOT EXISTS idx_events_kind ON session_events(kind);

-- Metrics indexes
CREATE INDEX IF NOT EXISTS idx_metrics_thread ON metrics(thread_id);
CREATE INDEX IF NOT EXISTS idx_metrics_type ON metrics(metric_type);
CREATE INDEX IF NOT EXISTS idx_metrics_timestamp ON metrics(timestamp);
"#;

/// 插入初始 schema 版本。
pub const INSERT_SCHEMA_VERSION: &str = r#"
INSERT OR IGNORE INTO schema_version (version, applied_at)
VALUES (2, strftime('%s', 'now'));
"#;

/// 获取当前 schema 版本。
pub const GET_SCHEMA_VERSION: &str = r#"
SELECT MAX(version) FROM schema_version;
"#;

/// 获取所有 schema 初始化 SQL。
pub fn init_schema_sql() -> String {
    format!(
        "{}\n{}\n{}",
        CREATE_TABLES, CREATE_INDEXES, INSERT_SCHEMA_VERSION
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_schema_sql_valid() {
        // 基本健全性检查，确保 schema SQL 非空
        assert!(!CREATE_TABLES.is_empty());
        assert!(!CREATE_INDEXES.is_empty());
        assert!(!init_schema_sql().is_empty());
    }

    #[test]
    fn test_schema_version() {
        assert_eq!(SCHEMA_VERSION, 2);
    }
}
