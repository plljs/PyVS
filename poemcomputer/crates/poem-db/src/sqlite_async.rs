//! Async SQLite implementation using sqlx.

use crate::error::{DatabaseError, DatabaseResult};
use crate::schema;
use crate::types::*;
use crate::{
    CreateGoalParams, CreateThreadParams, GoalPatch, GoalStore, ListEventsParams,
    ListThreadsParams, MemoryStore, SessionEvent, ThreadMetadataPatch, ThreadStore, ThreadsPage,
};
use async_trait::async_trait;
use poem_protocol::SessionId;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions, SqliteSynchronous,
};
use std::path::PathBuf;
use tracing::{debug, info};

/// Acquire SQLite's writer reservation before taking an authorization/version snapshot.
/// SQLx 0.8.0 has no custom BEGIN API. A zero-row UPDATE obtains the same
/// writer reservation without changing records; the transaction remains RAII managed.
/// This prevents WAL read-to-write upgrades failing immediately with SQLITE_BUSY.
pub(crate) async fn begin_write_transaction(
    pool: &SqlitePool,
) -> DatabaseResult<sqlx::Transaction<'_, sqlx::Sqlite>> {
    let mut transaction = pool.begin().await.map_err(DatabaseError::Sqlite)?;
    sqlx::query("UPDATE memories SET value=value WHERE 0")
        .execute(&mut *transaction)
        .await
        .map_err(DatabaseError::Sqlite)?;
    Ok(transaction)
}
/// Async SQLite thread store.
pub struct SqliteThreadStore {
    pool: SqlitePool,
}

impl SqliteThreadStore {
    /// Create a new SQLite thread store.
    pub async fn new(db_path: impl AsRef<std::path::Path>) -> DatabaseResult<Self> {
        let db_path = db_path.as_ref();
        // Every memory/goal store delegates here, including first-use recovery reads.
        if let Some(parent) = db_path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
        {
            std::fs::create_dir_all(parent).map_err(DatabaseError::Io)?;
        }
        let options = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .foreign_keys(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Full)
            .busy_timeout(std::time::Duration::from_secs(10));

        debug!("Connecting to SQLite database: {}", db_path.display());

        let pool = SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(options)
            .await
            .map_err(DatabaseError::Sqlite)?;

        // Initialize schema
        let store = Self { pool };
        store.init_schema().await?;

        info!("SQLite database initialized: {}", db_path.display());
        Ok(store)
    }

    /// Create from existing pool.
    pub fn from_pool(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Get a reference to the pool.
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Initialize database schema.
    async fn init_schema(&self) -> DatabaseResult<()> {
        debug!("Initializing database schema");
        sqlx::raw_sql(schema::CREATE_TABLES)
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
        migrate_memory_schema(&self.pool).await?;
        crate::memory_outbox::initialize(&self.pool).await?;
        crate::memos_task_status::initialize(&self.pool).await?;
        crate::memos_skill_publications::initialize(&self.pool).await?;
        crate::memos_users::initialize(&self.pool).await?;
        crate::memos_cube_registration::initialize(&self.pool).await?;
        crate::memos_local_cubes::initialize(&self.pool).await?;
        sqlx::raw_sql(schema::CREATE_INDEXES)
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
        sqlx::raw_sql(schema::INSERT_SCHEMA_VERSION)
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;

        debug!("Schema initialization complete");
        Ok(())
    }

    /// Close the connection pool.
    pub async fn close(&self) {
        self.pool.close().await;
    }
}

async fn migrate_memory_schema(pool: &SqlitePool) -> DatabaseResult<()> {
    let columns: Vec<(i64, String, String, i64, Option<String>, i64)> =
        sqlx::query_as("PRAGMA table_info(memories)")
            .fetch_all(pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
    let existing = columns
        .into_iter()
        .map(|(_, name, _, _, _, _)| name)
        .collect::<std::collections::BTreeSet<_>>();
    let additions = [
        ("metadata_json", "TEXT NOT NULL DEFAULT '{}'"),
        ("updated_at", "INTEGER NOT NULL DEFAULT 0"),
        ("accessed_at", "INTEGER"),
        ("source", "TEXT NOT NULL DEFAULT 'conversation'"),
        ("workspace_id", "TEXT NOT NULL DEFAULT ''"),
        ("owner_user_id", "TEXT"),
        ("owner_agent_id", "TEXT"),
        ("deleted_at", "INTEGER"),
        ("deleted_by", "TEXT"),
        ("deletion_reason", "TEXT"),
        ("embedding_model", "TEXT"),
        ("embedding_version", "TEXT"),
        ("embedding_dimension", "INTEGER"),
        ("embedding_normalized", "INTEGER NOT NULL DEFAULT 0"),
    ];
    for (name, declaration) in additions {
        if !existing.contains(name) {
            let statement = format!("ALTER TABLE memories ADD COLUMN {name} {declaration}");
            sqlx::query(&statement)
                .execute(pool)
                .await
                .map_err(DatabaseError::Sqlite)?;
        }
    }
    sqlx::query("UPDATE memories SET updated_at = created_at WHERE updated_at = 0")
        .execute(pool)
        .await
        .map_err(DatabaseError::Sqlite)?;
    let mut transaction = begin_write_transaction(pool).await?;
    let graph_schema: Option<String> = sqlx::query_scalar(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='memory_edges'",
    )
    .fetch_optional(&mut *transaction)
    .await
    .map_err(DatabaseError::Sqlite)?;
    if graph_schema.is_some_and(|schema| !schema.contains("'MERGED_TO'")) {
        for statement in [
            "ALTER TABLE memory_edges RENAME TO memory_edges_legacy",
            "CREATE TABLE memory_edges(source_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,target_id TEXT NOT NULL REFERENCES memories(id) ON DELETE CASCADE,relation TEXT NOT NULL CHECK(relation IN ('RELATED','PARENT','MATERIAL','SUMMARY','FOLLOWING','PRECEDING','MERGED_TO')),PRIMARY KEY(source_id,target_id,relation))",
            "INSERT INTO memory_edges SELECT source_id,target_id,relation FROM memory_edges_legacy",
            "DROP TABLE memory_edges_legacy",
            "CREATE INDEX idx_memory_edges_target ON memory_edges(target_id,relation)",
        ] {
            sqlx::query(statement)
                .execute(&mut *transaction)
                .await
                .map_err(DatabaseError::Sqlite)?;
        }
    }
    transaction.commit().await.map_err(DatabaseError::Sqlite)?;
    Ok(())
}

#[async_trait]
impl ThreadStore for SqliteThreadStore {
    async fn create_thread(&self, params: CreateThreadParams) -> DatabaseResult<ThreadMetadata> {
        let id = SessionId::new(uuid::Uuid::now_v7().to_string())
            .map_err(|e| DatabaseError::InvalidInput(e.to_string()))?;
        let now = chrono::Utc::now().timestamp();
        let status = ThreadStatus::Active.as_str();
        let name = params.name.as_deref().unwrap_or("");
        let model = params.model.as_deref().unwrap_or("");
        let parent_id = params
            .parent_thread_id
            .as_ref()
            .map(|s| s.as_str())
            .unwrap_or("");
        let working_dir = params.working_dir.to_string_lossy();

        sqlx::query(
            r#"
            INSERT INTO threads (id, name, created_at, updated_at, working_dir, model, status, message_count, goal_id, parent_thread_id, metadata_json)
            VALUES (?, ?, ?, ?, ?, ?, ?, 0, NULL, ?, '{}')
            "#,
        )
        .bind(id.as_str())
        .bind(name)
        .bind(now)
        .bind(now)
        .bind(working_dir.as_ref())
        .bind(model)
        .bind(status)
        .bind(parent_id)
        .execute(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        Ok(ThreadMetadata {
            id: id.clone(),
            name: params.name,
            created_at: now,
            updated_at: now,
            working_dir: params.working_dir,
            model: params.model,
            status: ThreadStatus::Active,
            message_count: 0,
            goal_id: None,
            parent_thread_id: params.parent_thread_id,
            metadata: serde_json::Map::new(),
        })
    }

    async fn read_thread(&self, id: &SessionId) -> DatabaseResult<Option<ThreadMetadata>> {
        let row = sqlx::query_as::<_, ThreadRow>("SELECT * FROM threads WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;

        row.map(ThreadRow::try_into_metadata).transpose()
    }

    async fn update_thread(
        &self,
        id: &SessionId,
        patch: ThreadMetadataPatch,
    ) -> DatabaseResult<()> {
        let now = chrono::Utc::now().timestamp();
        let thread = self
            .read_thread(id)
            .await?
            .ok_or_else(|| DatabaseError::ThreadNotFound(id.as_str().to_string()))?;

        let name = patch.name.unwrap_or(thread.name.unwrap_or_default());
        let working_dir = patch
            .working_dir
            .unwrap_or(thread.working_dir)
            .to_string_lossy()
            .to_string();
        let model = patch.model.unwrap_or(thread.model.unwrap_or_default());
        let status = patch.status.unwrap_or(thread.status).as_str();
        let message_count = patch.message_count.unwrap_or(thread.message_count);
        let goal_id = patch.goal_id.unwrap_or(thread.goal_id.unwrap_or_default());

        sqlx::query(
            r#"
            UPDATE threads
            SET name = ?, updated_at = ?, working_dir = ?, model = ?, status = ?, message_count = ?, goal_id = ?
            WHERE id = ?
            "#,
        )
        .bind(&name)
        .bind(now)
        .bind(&working_dir)
        .bind(&model)
        .bind(status)
        .bind(message_count as i64)
        .bind(&goal_id)
        .bind(id.as_str())
        .execute(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        Ok(())
    }

    async fn list_threads(&self, params: ListThreadsParams) -> DatabaseResult<ThreadsPage> {
        let limit = params.limit.unwrap_or(100) as i64;
        let offset = params.offset.unwrap_or(0) as i64;
        let status = params.status.unwrap_or(ThreadStatus::Active).as_str();

        let threads = sqlx::query_as::<_, ThreadRow>(
            r#"
            SELECT * FROM threads
            WHERE status = ?
            ORDER BY created_at DESC
            LIMIT ? OFFSET ?
            "#,
        )
        .bind(status)
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        let total: (i64,) = sqlx::query_as("SELECT COUNT(*) FROM threads WHERE status = ?")
            .bind(status)
            .fetch_one(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;

        Ok(ThreadsPage {
            threads: threads
                .into_iter()
                .map(ThreadRow::try_into_metadata)
                .collect::<DatabaseResult<Vec<_>>>()?,
            total: total.0 as u64,
            has_more: (offset + limit) < total.0,
        })
    }

    async fn delete_thread(&self, id: &SessionId) -> DatabaseResult<()> {
        sqlx::query("DELETE FROM threads WHERE id = ?")
            .bind(id.as_str())
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;

        Ok(())
    }

    async fn archive_thread(&self, id: &SessionId) -> DatabaseResult<()> {
        let now = chrono::Utc::now().timestamp();

        sqlx::query("UPDATE threads SET status = 'archived', updated_at = ? WHERE id = ?")
            .bind(now)
            .bind(id.as_str())
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;

        Ok(())
    }

    async fn append_events(
        &self,
        thread_id: &SessionId,
        events: &[SessionEvent],
    ) -> DatabaseResult<()> {
        for event in events {
            let kind = event.kind.as_str();
            let content = serde_json::to_string(&event.content)?;
            let timestamp = event.timestamp;

            sqlx::query(
                r#"
                INSERT INTO session_events (thread_id, kind, content, timestamp)
                VALUES (?, ?, ?, ?)
                "#,
            )
            .bind(thread_id.as_str())
            .bind(kind)
            .bind(&content)
            .bind(timestamp)
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
        }

        Ok(())
    }

    async fn read_events(
        &self,
        thread_id: &SessionId,
        params: ListEventsParams,
    ) -> DatabaseResult<Vec<SessionEvent>> {
        let limit = params.limit.unwrap_or(1000) as i64;
        let offset = params.offset.unwrap_or(0) as i64;

        let rows = sqlx::query_as::<_, EventRow>(
            r#"
            SELECT id, thread_id, kind, content, timestamp
            FROM session_events
            WHERE thread_id = ?
            ORDER BY timestamp ASC
            LIMIT ? OFFSET ?
            "#,
        )
        .bind(thread_id.as_str())
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        rows.into_iter().map(EventRow::try_into_event).collect()
    }

    async fn count_events(&self, thread_id: &SessionId) -> DatabaseResult<u64> {
        let count: (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM session_events WHERE thread_id = ?")
                .bind(thread_id.as_str())
                .fetch_one(&self.pool)
                .await
                .map_err(DatabaseError::Sqlite)?;

        Ok(count.0 as u64)
    }
}

/// Async SQLite goal store.
pub struct SqliteGoalStore {
    pool: SqlitePool,
}

impl SqliteGoalStore {
    /// Create a new SQLite goal store.
    pub async fn new(db_path: impl AsRef<std::path::Path>) -> DatabaseResult<Self> {
        let thread_store = SqliteThreadStore::new(db_path).await?;
        Ok(Self {
            pool: thread_store.pool().clone(),
        })
    }

    /// Create from existing pool.
    pub fn from_pool(pool: SqlitePool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl GoalStore for SqliteGoalStore {
    async fn create_goal(&self, params: CreateGoalParams) -> DatabaseResult<Goal> {
        let id = uuid::Uuid::now_v7().to_string();
        let now = chrono::Utc::now().timestamp();
        let parent_id = params.parent_goal_id.as_deref().unwrap_or("");

        sqlx::query(
            r#"
            INSERT INTO goals (id, thread_id, description, status, created_at, updated_at, progress, parent_goal_id, sub_goals_json)
            VALUES (?, ?, ?, 'pending', ?, ?, 0.0, ?, '[]')
            "#,
        )
        .bind(&id)
        .bind(params.thread_id.as_str())
        .bind(&params.description)
        .bind(now)
        .bind(now)
        .bind(parent_id)
        .execute(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        Ok(Goal {
            id: id.clone(),
            thread_id: params.thread_id,
            description: params.description,
            status: GoalStatus::Pending,
            created_at: now,
            updated_at: now,
            progress: 0.0,
            parent_goal_id: params.parent_goal_id,
            sub_goals: Vec::new(),
        })
    }

    async fn read_goal(&self, id: &GoalId) -> DatabaseResult<Option<Goal>> {
        let row = sqlx::query_as::<_, GoalRow>("SELECT * FROM goals WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;

        row.map(GoalRow::try_into_goal).transpose()
    }

    async fn update_goal(&self, id: &GoalId, patch: GoalPatch) -> DatabaseResult<()> {
        let now = chrono::Utc::now().timestamp();
        let goal = self
            .read_goal(id)
            .await?
            .ok_or_else(|| DatabaseError::GoalNotFound(id.clone()))?;

        let status = patch.status.unwrap_or(goal.status).as_str();
        let progress = patch.progress.unwrap_or(goal.progress);
        let description = patch.description.unwrap_or(goal.description);

        sqlx::query(
            r#"
            UPDATE goals
            SET status = ?, progress = ?, description = ?, updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(status)
        .bind(progress)
        .bind(&description)
        .bind(now)
        .bind(id.as_str())
        .execute(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        Ok(())
    }

    async fn list_goals(&self, thread_id: &SessionId) -> DatabaseResult<Vec<Goal>> {
        let rows = sqlx::query_as::<_, GoalRow>(
            "SELECT * FROM goals WHERE thread_id = ? ORDER BY created_at ASC",
        )
        .bind(thread_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        rows.into_iter().map(GoalRow::try_into_goal).collect()
    }

    async fn delete_goal(&self, id: &GoalId) -> DatabaseResult<()> {
        sqlx::query("DELETE FROM goals WHERE id = ?")
            .bind(id.as_str())
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;

        Ok(())
    }

    async fn get_active_goal(&self, thread_id: &SessionId) -> DatabaseResult<Option<Goal>> {
        let row = sqlx::query_as::<_, GoalRow>(
            r#"
            SELECT * FROM goals
            WHERE thread_id = ? AND status IN ('pending', 'in_progress')
            ORDER BY created_at ASC
            LIMIT 1
            "#,
        )
        .bind(thread_id.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        row.map(GoalRow::try_into_goal).transpose()
    }
}

/// Async SQLite memory store.
pub struct SqliteMemoryStore {
    pub(crate) pool: SqlitePool,
}
pub struct MutationLogContext {
    pub task_id: Option<String>,
    pub trigger_source: String,
}
pub struct GraphResolutionInputs {
    pub source: MemoryEntry,
    pub candidates: Vec<MemoryEntry>,
}

impl SqliteMemoryStore {
    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Delete one exact authorized record. Keys are not unique across scopes,
    /// owners or source sessions and must not identify a row selected in a UI.
    pub async fn tombstone_memory_entry(
        &self,
        access: &MemoryAccessContext,
        id: &str,
        reason: &str,
    ) -> DatabaseResult<bool> {
        if id.trim().is_empty() || reason.trim().is_empty() {
            return Err(DatabaseError::InvalidInput(
                "memory ID and deletion reason are required".into(),
            ));
        }
        let mut transaction = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        let row = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id = ?")
            .bind(id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(DatabaseError::Sqlite)?;
        let Some(row) = row else {
            return Ok(false);
        };
        let entry = row.try_into_memory()?;
        if !entry.is_authorized_for(access) {
            return Ok(false);
        }
        let actor = access
            .agent_id
            .as_deref()
            .or(access.user_id.as_deref())
            .unwrap_or("system");
        let now = chrono::Utc::now().timestamp();
        let result = sqlx::query("UPDATE memories SET metadata_json = json_set(metadata_json, '$.status', 'deleted'), deleted_at = ?, deleted_by = ?, deletion_reason = ?, updated_at = ? WHERE id = ? AND deleted_at IS NULL")
            .bind(now).bind(actor).bind(reason).bind(now).bind(id)
            .execute(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
        transaction.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(result.rows_affected() > 0)
    }

    /// Count live durable memory records for migration/status reporting.
    pub async fn count_live_memories(&self) -> DatabaseResult<u64> {
        let count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM memories WHERE deleted_at IS NULL")
                .fetch_one(&self.pool)
                .await
                .map_err(DatabaseError::Sqlite)?;
        Ok(count.max(0) as u64)
    }

    pub async fn record_metric(
        &self,
        thread_id: Option<&str>,
        metric_type: &str,
        value: f64,
    ) -> DatabaseResult<()> {
        if metric_type.trim().is_empty() || !value.is_finite() {
            return Err(DatabaseError::InvalidInput("invalid metric".into()));
        }
        // Reads may use a session ID before any transcript is persisted.
        // Keep the metric without manufacturing a thread merely for telemetry.
        sqlx::query("INSERT INTO metrics(thread_id, metric_type, value, timestamp) VALUES((SELECT id FROM threads WHERE id=?),?,?,?)")
            .bind(thread_id)
            .bind(metric_type)
            .bind(value)
            .bind(chrono::Utc::now().timestamp())
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
        Ok(())
    }

    /// Re-embed in bounded pages using the canonical compare-and-swap writer.
    /// Completed pages remain committed on a later provider failure.
    pub async fn reembed_all<F>(
        &self,
        access: &MemoryAccessContext,
        model: &str,
        version: &str,
        dimension: u32,
        embed: F,
    ) -> DatabaseResult<u64>
    where
        F: Fn(&[String]) -> Result<Vec<Vec<f64>>, String>,
    {
        if model.trim().is_empty() || version.trim().is_empty() || dimension == 0 {
            return Err(DatabaseError::InvalidInput(
                "embedding model, version and dimension are required".into(),
            ));
        }
        let mut cursor = String::new();
        let mut updated = 0;
        loop {
            let rows: Vec<(String, String)> = if access.system {
                sqlx::query_as("SELECT id, value FROM memories WHERE deleted_at IS NULL AND id > ? ORDER BY id LIMIT 32")
                    .bind(&cursor).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?
            } else {
                sqlx::query_as("SELECT id, value FROM memories WHERE (workspace_id=? OR ? OR workspace_id='') AND (owner_user_id IS NULL OR owner_user_id=?) AND (owner_agent_id IS NULL OR owner_agent_id=?) AND (? OR scope!='session' OR thread_id=?) AND deleted_at IS NULL AND (expires_at IS NULL OR expires_at=0 OR expires_at>?) AND id > ? ORDER BY id LIMIT 32")
                    .bind(&access.workspace_id)
                    .bind(access.allow_cross_workspace)
                    .bind(&access.user_id)
                    .bind(&access.agent_id)
                    .bind(access.allow_cross_session)
                    .bind(&access.session_id)
                    .bind(chrono::Utc::now().timestamp())
                    .bind(&cursor)
                    .fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?
            };
            if rows.is_empty() {
                break;
            }
            let texts = rows
                .iter()
                .map(|(_, value)| value.clone())
                .collect::<Vec<_>>();
            let vectors = embed(&texts).map_err(DatabaseError::InvalidInput)?;
            if vectors.len() != rows.len()
                || vectors
                    .iter()
                    .any(|v| v.len() != dimension as usize || v.iter().any(|n| !n.is_finite()))
            {
                return Err(DatabaseError::InvalidInput(
                    "embedding provider returned an unexpected shape or nonfinite value".into(),
                ));
            }
            for ((id, text), vector) in rows.iter().zip(vectors) {
                updated += u64::from(
                    self.update_memory_embedding(access, id, text, model, version, &vector)
                        .await?,
                );
            }
            cursor = rows.last().unwrap().0.clone();
        }
        Ok(updated)
    }

    /// Return authorized memory IDs reachable from `seeds` through at most
    /// `max_hops` edges. The recursive CTE keeps SQLite graph expansion
    /// bounded and cycle-free.
    pub async fn expand_memory_ids(
        &self,
        access: &MemoryAccessContext,
        seeds: &[String],
        max_hops: u32,
    ) -> DatabaseResult<Vec<String>> {
        self.expand_memory_ids_with_options(
            access,
            seeds,
            max_hops,
            256,
            &["RELATED", "PARENT", "MATERIAL", "SUMMARY"],
        )
        .await
    }

    pub async fn expand_memory_ids_with_options(
        &self,
        access: &MemoryAccessContext,
        seeds: &[String],
        max_hops: u32,
        max_results: u32,
        relations: &[&str],
    ) -> DatabaseResult<Vec<String>> {
        self.expand_memory_ids_scoped(access, seeds, max_hops, max_results, relations, None, None)
            .await
    }

    /// Cube-local fallback: every traversed node must be visible to this caller.
    pub async fn expand_memory_ids_in_cube(
        &self,
        access: &MemoryAccessContext,
        seeds: &[String],
        max_hops: u32,
        max_results: u32,
        cube: &str,
    ) -> DatabaseResult<Vec<String>> {
        self.expand_memory_ids_scoped(
            access,
            seeds,
            max_hops,
            max_results,
            &["RELATED", "PARENT", "MATERIAL", "SUMMARY"],
            Some(cube),
            None,
        )
        .await
    }

    /// Graph expansion variant for callers that already hold the authorized
    /// candidate snapshot from the same request.
    pub async fn expand_memory_ids_in_cube_with_visible_ids(
        &self,
        access: &MemoryAccessContext,
        seeds: &[String],
        max_hops: u32,
        max_results: u32,
        cube: &str,
        visible_ids: &[String],
    ) -> DatabaseResult<Vec<String>> {
        self.expand_memory_ids_scoped(
            access,
            seeds,
            max_hops,
            max_results,
            &["RELATED", "PARENT", "MATERIAL", "SUMMARY"],
            Some(cube),
            Some(visible_ids),
        )
        .await
    }

    async fn expand_memory_ids_scoped(
        &self,
        access: &MemoryAccessContext,
        seeds: &[String],
        max_hops: u32,
        max_results: u32,
        relations: &[&str],
        cube: Option<&str>,
        visible_ids: Option<&[String]>,
    ) -> DatabaseResult<Vec<String>> {
        if seeds.is_empty()
            || seeds.len() > 256
            || !(1..=3).contains(&max_hops)
            || !(1..=4096).contains(&max_results)
            || relations.is_empty()
            || relations
                .iter()
                .any(|r| !["RELATED", "PARENT", "MATERIAL", "SUMMARY", "FOLLOWING"].contains(r))
        {
            return Err(DatabaseError::InvalidInput(
                "invalid graph expansion bounds or relations".into(),
            ));
        }
        let visible = match visible_ids {
            Some(ids) => {
                let encoded = serde_json::to_string(ids)?;
                let rows = if access.system {
                    sqlx::query_as::<_, MemoryRow>(
                        "SELECT m.* FROM memories m JOIN json_each(?) requested ON requested.value=m.id WHERE m.deleted_at IS NULL",
                    )
                    .bind(&encoded)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(DatabaseError::Sqlite)?
                } else {
                    sqlx::query_as::<_, MemoryRow>(
                        "SELECT m.* FROM memories m JOIN json_each(?) requested ON requested.value=m.id WHERE (m.workspace_id=? OR ? OR m.workspace_id='') AND (m.owner_user_id IS NULL OR m.owner_user_id=?) AND (m.owner_agent_id IS NULL OR m.owner_agent_id=?) AND (? OR m.scope!='session' OR m.thread_id=?) AND m.deleted_at IS NULL AND (m.expires_at IS NULL OR m.expires_at=0 OR m.expires_at>?)",
                    )
                    .bind(&encoded)
                    .bind(&access.workspace_id)
                    .bind(access.allow_cross_workspace)
                    .bind(&access.user_id)
                    .bind(&access.agent_id)
                    .bind(access.allow_cross_session)
                    .bind(&access.session_id)
                    .bind(chrono::Utc::now().timestamp())
                    .fetch_all(&self.pool)
                    .await
                    .map_err(DatabaseError::Sqlite)?
                };
                rows.into_iter()
                    .map(MemoryRow::try_into_memory)
                    .filter_map(|entry| match entry {
                        Ok(entry)
                            if entry.is_authorized_for(access)
                                && cube.is_none_or(|cube| {
                                    crate::memos_cube_store::in_cube(&entry, access, cube)
                                }) =>
                        {
                            Some(Ok(entry.id))
                        }
                        Ok(_) => None,
                        Err(error) => Some(Err(error)),
                    })
                    .collect::<DatabaseResult<Vec<_>>>()?
            }
            None => self
                .list_memories_authorized(access)
                .await?
                .into_iter()
                .filter(|entry| {
                    cube.is_none_or(|cube| crate::memos_cube_store::in_cube(entry, access, cube))
                })
                .map(|entry| entry.id)
                .collect::<Vec<_>>(),
        };
        // Bind JSON arrays rather than interpolating IDs or relation names into SQL.
        // The allowed CTE also prevents traversing an invisible intermediate node.
        let rows: Vec<(String,)> = sqlx::query_as(
            "WITH RECURSIVE allowed(id) AS (SELECT value FROM json_each(?)),
             reach(id, depth) AS (
               SELECT id, 0 FROM allowed WHERE id IN (SELECT value FROM json_each(?))
               UNION
               SELECT CASE WHEN e.source_id=r.id THEN e.target_id ELSE e.source_id END, r.depth+1
               FROM memory_edges e JOIN reach r ON (e.source_id=r.id OR e.target_id=r.id)
               JOIN allowed a ON a.id=CASE WHEN e.source_id=r.id THEN e.target_id ELSE e.source_id END
               WHERE r.depth < ? AND e.relation IN (SELECT value FROM json_each(?))
             ) SELECT id FROM reach GROUP BY id ORDER BY MIN(depth), id LIMIT ?")
            .bind(serde_json::to_string(&visible)?)
            .bind(serde_json::to_string(seeds)?)
            .bind(i64::from(max_hops))
            .bind(serde_json::to_string(relations)?)
            .bind(i64::from(max_results))
            .fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    /// Find a previously persisted feedback task under the caller's exact ACL.
    /// This is the durable consumer's idempotency fence for queue redelivery.
    pub async fn find_feedback_task(
        &self,
        access: &MemoryAccessContext,
        task_id: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        if task_id.trim().is_empty() {
            return Err(DatabaseError::InvalidInput(
                "feedback task ID cannot be empty".into(),
            ));
        }
        let row = sqlx::query_as::<_, MemoryRow>(
            "SELECT * FROM memories WHERE workspace_id=? AND owner_user_id IS ? AND owner_agent_id IS ? AND (source='mem_feedback' OR (json_extract(metadata_json,'$.source')='mem_feedback' AND json_extract(metadata_json,'$.feedback')=1)) AND deleted_at IS NULL AND (json_extract(metadata_json,'$.feedback_task_id')=? OR EXISTS (SELECT 1 FROM json_each(json_extract(metadata_json,'$.feedback_task_ids')) WHERE value=?)) ORDER BY created_at DESC LIMIT 1",
        )
        .bind(&access.workspace_id)
        .bind(&access.user_id)
        .bind(&access.agent_id)
        .bind(task_id)
        .bind(task_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;
        let Some(entry) = row.map(MemoryRow::try_into_memory).transpose()? else {
            return Ok(None);
        };
        if !entry.is_acl_authorized_for(access) || entry.is_expired() {
            return Ok(None);
        }
        Ok(Some(entry))
    }

    /// Snapshot authorized live graph candidates for NodeHandler.detect. Model
    /// calls happen after this read transaction; writes fence these snapshots.
    pub async fn graph_resolution_inputs(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        id: &str,
    ) -> DatabaseResult<Option<GraphResolutionInputs>> {
        let user = access.user_id.as_deref().ok_or_else(|| {
            DatabaseError::InvalidInput("graph detection requires authenticated user".into())
        })?;
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let Some(row) = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?
        else {
            return Ok(None);
        };
        let source = row.try_into_memory()?;
        if !source.is_acl_authorized_for(access)
            || source.workspace_id != access.workspace_id
            || source.metadata["mem_cube_id"].as_str() != Some(cube)
        {
            return Err(DatabaseError::InvalidInput(
                "graph source access denied".into(),
            ));
        }
        if !source.is_recallable() {
            return Ok(None);
        }
        let kind = source.metadata["memory_type"]
            .as_str()
            .ok_or_else(|| DatabaseError::InvalidInput("graph source type missing".into()))?;
        let vector: Vec<f64> = serde_json::from_value(source.metadata["embedding"].clone())
            .map_err(|_| DatabaseError::InvalidInput("graph source embedding missing".into()))?;
        if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
            return Err(DatabaseError::InvalidInput(
                "graph source embedding invalid".into(),
            ));
        }
        let rows=sqlx::query_as::<_,MemoryRow>("SELECT * FROM memories WHERE workspace_id=? AND json_extract(metadata_json,'$.mem_cube_id')=? AND json_extract(metadata_json,'$.memory_type')=? AND deleted_at IS NULL ORDER BY id")
            .bind(&access.workspace_id).bind(cube).bind(kind).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut candidates = Vec::new();
        for row in rows {
            let entry = row.try_into_memory()?;
            let identity = |entry: &MemoryEntry| {
                (
                    entry.embedding_model.clone().or_else(|| {
                        entry.metadata["embedding_model"]
                            .as_str()
                            .map(str::to_string)
                    }),
                    entry.embedding_version.clone().or_else(|| {
                        entry.metadata["embedding_version"]
                            .as_str()
                            .map(str::to_string)
                    }),
                )
            };
            // Canonical columns take precedence; old records may omit redundant
            // metadata identity while freshly fused records include it.
            if !entry.is_authorized_for(access) || identity(&entry) != identity(&source) {
                continue;
            }
            let Ok(embedding) =
                serde_json::from_value::<Vec<f64>>(entry.metadata["embedding"].clone())
            else {
                continue;
            };
            if embedding.len() != vector.len() || embedding.iter().any(|value| !value.is_finite()) {
                continue;
            }
            candidates.push(entry);
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(Some(GraphResolutionInputs { source, candidates }))
    }
    /// Atomically revise existing memories with ownership and metadata-version checks.
    /// None content is a tombstone; caller metadata never changes canonical ownership columns.
    pub async fn revise_memory_batch(
        &self,
        access: &MemoryAccessContext,
        changes: &[(String, u64, Option<String>, serde_json::Value)],
    ) -> DatabaseResult<()> {
        self.revise_memory_batch_with_snapshots(access, changes, None)
            .await
    }
    /// Optional exact snapshots detect content/metadata changes that did not increment a version.
    pub async fn revise_memory_batch_with_snapshots(
        &self,
        access: &MemoryAccessContext,
        changes: &[(String, u64, Option<String>, serde_json::Value)],
        snapshots: Option<&[MemoryEntry]>,
    ) -> DatabaseResult<()> {
        self.mutate_memory_batch(access, &[], changes, snapshots)
            .await
    }
    /// Insert and revise in one transaction; insertion conflicts never overwrite existing records.
    pub async fn mutate_memory_batch(
        &self,
        access: &MemoryAccessContext,
        inserts: &[MemoryEntry],
        changes: &[(String, u64, Option<String>, serde_json::Value)],
        snapshots: Option<&[MemoryEntry]>,
    ) -> DatabaseResult<()> {
        self.mutate_memory_batch_in_cube(access, inserts, changes, snapshots, None)
            .await
    }
    /// Cube registry authorization is evaluated within the mutation transaction.
    pub async fn mutate_memory_batch_in_cube(
        &self,
        access: &MemoryAccessContext,
        inserts: &[MemoryEntry],
        changes: &[(String, u64, Option<String>, serde_json::Value)],
        snapshots: Option<&[MemoryEntry]>,
        cube: Option<&str>,
    ) -> DatabaseResult<()> {
        self.mutate_memory_batch_with_tasks(access, inserts, changes, snapshots, cube, &[])
            .await
    }
    /// Commit canonical mutations and authorized durable followups in one transaction.
    pub async fn mutate_memory_batch_with_tasks(
        &self,
        access: &MemoryAccessContext,
        inserts: &[MemoryEntry],
        changes: &[(String, u64, Option<String>, serde_json::Value)],
        snapshots: Option<&[MemoryEntry]>,
        cube: Option<&str>,
        tasks: &[serde_json::Value],
    ) -> DatabaseResult<()> {
        self.mutate_memory_batch_with_graph(access, inserts, changes, snapshots, cube, tasks, &[])
            .await
    }
    pub async fn mutate_memory_batch_with_graph(
        &self,
        access: &MemoryAccessContext,
        inserts: &[MemoryEntry],
        changes: &[(String, u64, Option<String>, serde_json::Value)],
        snapshots: Option<&[MemoryEntry]>,
        cube: Option<&str>,
        tasks: &[serde_json::Value],
        edges: &[(String, String, String)],
    ) -> DatabaseResult<()> {
        self.mutate_memory_batch_with_graph_logs(
            access, inserts, changes, snapshots, cube, tasks, edges, false,
        )
        .await
    }
    pub async fn mutate_memory_batch_with_graph_logs(
        &self,
        access: &MemoryAccessContext,
        inserts: &[MemoryEntry],
        changes: &[(String, u64, Option<String>, serde_json::Value)],
        snapshots: Option<&[MemoryEntry]>,
        cube: Option<&str>,
        tasks: &[serde_json::Value],
        edges: &[(String, String, String)],
        log_inserts: bool,
    ) -> DatabaseResult<()> {
        self.mutate_memory_batch_with_graph_context(
            access,
            inserts,
            changes,
            snapshots,
            cube,
            tasks,
            edges,
            log_inserts,
            None,
        )
        .await
    }
    pub async fn mutate_memory_batch_with_graph_context(
        &self,
        access: &MemoryAccessContext,
        inserts: &[MemoryEntry],
        changes: &[(String, u64, Option<String>, serde_json::Value)],
        snapshots: Option<&[MemoryEntry]>,
        cube: Option<&str>,
        tasks: &[serde_json::Value],
        edges: &[(String, String, String)],
        log_inserts: bool,
        log_context: Option<&MutationLogContext>,
    ) -> DatabaseResult<()> {
        self.mutate_memory_graph_transaction(
            access,
            inserts,
            changes,
            snapshots,
            cube,
            tasks,
            edges,
            log_inserts,
            log_context,
            None,
            None,
        )
        .await
    }
    /// Atomically persist NodeHandler fusion, canonical source revisions and
    /// inherited relationships. Original edges remain on archived source nodes,
    /// matching _resolve_in_graph; MERGED_TO records their lineage.
    pub async fn merge_memory_nodes(
        &self,
        access: &MemoryAccessContext,
        merged: &MemoryEntry,
        sources: &[MemoryEntry],
        cube: &str,
        log_context: Option<&MutationLogContext>,
    ) -> DatabaseResult<()> {
        if sources.len() != 2
            || sources[0].id == sources[1].id
            || sources.iter().any(|source| source.id == merged.id)
        {
            return Err(DatabaseError::InvalidInput(
                "fusion requires two distinct source nodes and a new target".into(),
            ));
        }
        let ids = sources
            .iter()
            .map(|source| source.id.clone())
            .collect::<Vec<_>>();
        let changes = sources
            .iter()
            .map(|source| {
                Ok((
                    source.id.clone(),
                    source.metadata["version"]
                        .as_u64()
                        .filter(|version| *version > 0)
                        .ok_or_else(|| {
                            DatabaseError::InvalidInput("fusion source version missing".into())
                        })?,
                    Some(source.value.clone()),
                    serde_json::json!({"status":"archived"}),
                ))
            })
            .collect::<DatabaseResult<Vec<_>>>()?;
        self.mutate_memory_graph_transaction(
            access,
            std::slice::from_ref(merged),
            &changes,
            Some(sources),
            Some(cube),
            &[],
            &[],
            true,
            log_context,
            Some((&ids, &merged.id)),
            None,
        )
        .await
    }
    /// NodeHandler._hard_update, with both model inputs fenced. The retained
    /// record is not rewritten or version-bumped. FK detachment and vector
    /// deletion triggers execute in the same transaction as the audit event.
    pub async fn keep_newer_memory_node(
        &self,
        access: &MemoryAccessContext,
        keep: &MemoryEntry,
        delete: &MemoryEntry,
        cube: &str,
        log_context: Option<&MutationLogContext>,
    ) -> DatabaseResult<()> {
        if keep.id == delete.id {
            return Err(DatabaseError::InvalidInput(
                "hard update requires distinct source nodes".into(),
            ));
        }
        let timestamp = |entry: &MemoryEntry| -> DatabaseResult<chrono::DateTime<chrono::Utc>> {
            let text = entry.metadata["updated_at"].as_str().ok_or_else(|| {
                DatabaseError::InvalidInput("hard update source time missing".into())
            })?;
            chrono::DateTime::parse_from_rfc3339(text)
                .map(|time| time.with_timezone(&chrono::Utc))
                .or_else(|_| {
                    chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f")
                        .map(|time| time.and_utc())
                })
                .map_err(|_| DatabaseError::InvalidInput("invalid hard update source time".into()))
        };
        if timestamp(keep)? < timestamp(delete)? {
            return Err(DatabaseError::InvalidInput(
                "hard update would retain the older node".into(),
            ));
        }
        let user = access.user_id.as_deref().ok_or_else(|| {
            DatabaseError::InvalidInput("hard update requires authenticated user".into())
        })?;
        let mut tx = begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        for expected in [keep, delete] {
            let entry = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
                .bind(&expected.id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(DatabaseError::Sqlite)?
                .ok_or_else(|| {
                    DatabaseError::InvalidInput("hard update source unavailable".into())
                })?
                .try_into_memory()?;
            if !entry.is_authorized_for(access)
                || entry.metadata["mem_cube_id"].as_str() != Some(cube)
                || entry.value != expected.value
                || entry.metadata != expected.metadata
                || entry.thread_id != expected.thread_id
                || entry.scope != expected.scope
                || entry.owner_user_id != expected.owner_user_id
                || entry.owner_agent_id != expected.owner_agent_id
                || entry.updated_at != expected.updated_at
                || entry.metadata["version"]
                    .as_u64()
                    .is_none_or(|version| version == 0)
            {
                return Err(DatabaseError::InvalidInput(
                    "hard update snapshot conflict or access denied".into(),
                ));
            }
        }
        sqlx::query("DELETE FROM memories WHERE id=?")
            .bind(&delete.id)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
        Self::mark_structure_dirty_in_transaction(&mut tx, access, cube).await?;
        let trigger = log_context
            .map(|context| context.trigger_source.as_str())
            .unwrap_or("Messages");
        let event_id = uuid::Uuid::now_v7().to_string();
        let next_version = delete.metadata["version"]
            .as_u64()
            .unwrap()
            .checked_add(1)
            .ok_or_else(|| DatabaseError::InvalidInput("hard update revision overflow".into()))?;
        let change = serde_json::json!({"log_source":"KNOWLEDGE_BASE_LOG","trigger_source":trigger,"operation":"DELETE","memory_id":delete.id,"content":null,"original_content":delete.value,"source_doc_id":delete.metadata["file_ids"].as_array().and_then(|ids|ids.first()),"previous_version":delete.metadata["version"],"version":next_version});
        let event = serde_json::json!({"item_id":event_id,"label":"knowledgeBaseUpdate","user_id":user,"mem_cube_id":cube,"task_id":log_context.and_then(|context|context.task_id.as_deref()),"from_memory_type":"UserInput","to_memory_type":"LongTermMemory","timestamp":chrono::Utc::now().to_rfc3339(),"log_content":"Knowledge Base Memory Update: 1 changes.","memory_len":1,"memcube_log_content":[change],"metadata":null});
        sqlx::query("INSERT INTO memos_event_logs(workspace,user_id,cube_id,event_id,payload) VALUES(?,?,?,?,?)").bind(&access.workspace_id).bind(user).bind(cube).bind(event_id).bind(event.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    /// Neo4j reorganizer's actual query selects activated nodes without any
    /// incoming or outgoing PARENT edge (other relation types are allowed).
    pub async fn structure_optimization_candidates(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        kind: &str,
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        if !matches!(kind, "LongTermMemory" | "UserMemory") {
            return Err(DatabaseError::InvalidInput(
                "invalid optimization scope".into(),
            ));
        }
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("optimization requires user".into()))?;
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let rows=sqlx::query_as::<_,MemoryRow>("SELECT m.* FROM memories m WHERE m.workspace_id=? AND json_extract(m.metadata_json,'$.mem_cube_id')=? AND json_extract(m.metadata_json,'$.memory_type')=? AND json_extract(m.metadata_json,'$.status')='activated' AND NOT EXISTS(SELECT 1 FROM memory_edges e WHERE e.relation='PARENT' AND (e.source_id=m.id OR e.target_id=m.id)) ORDER BY m.id")
            .bind(&access.workspace_id).bind(cube).bind(kind).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut output = Vec::new();
        for row in rows {
            let entry = row.try_into_memory()?;
            if entry.is_authorized_for(access) && entry.is_recallable() {
                output.push(entry);
            }
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(output)
    }
    /// Insert topic parents and their edges, fencing unchanged children without
    /// incrementing their revisions or rewriting their vectors.
    pub async fn commit_structure_nodes(
        &self,
        access: &MemoryAccessContext,
        parents: &[MemoryEntry],
        children: &[MemoryEntry],
        cube: &str,
        edges: &[(String, String)],
        log_context: Option<&MutationLogContext>,
    ) -> DatabaseResult<()> {
        if parents.is_empty() || children.is_empty() {
            return Err(DatabaseError::InvalidInput("empty structure commit".into()));
        }
        let child_ids: std::collections::BTreeSet<_> =
            children.iter().map(|entry| entry.id.as_str()).collect();
        let parent_ids: std::collections::BTreeSet<_> =
            parents.iter().map(|entry| entry.id.as_str()).collect();
        if child_ids.len() != children.len()
            || parent_ids.len() != parents.len()
            || !child_ids.is_disjoint(&parent_ids)
        {
            return Err(DatabaseError::InvalidInput(
                "duplicate structure IDs".into(),
            ));
        }
        let kind = children[0].metadata["memory_type"].as_str();
        if !matches!(kind, Some("LongTermMemory" | "UserMemory"))
            || children.iter().chain(parents).any(|entry| {
                entry.metadata["memory_type"].as_str() != kind
                    || entry.metadata["mem_cube_id"].as_str() != Some(cube)
                    || entry.metadata["version"].as_u64().is_none_or(|v| v == 0)
            })
        {
            return Err(DatabaseError::InvalidInput(
                "structure type/cube/revision mismatch".into(),
            ));
        }
        let mut unique = std::collections::BTreeSet::new();
        for (source, target) in edges {
            if source == target
                || !parent_ids.contains(source.as_str())
                || (!parent_ids.contains(target.as_str()) && !child_ids.contains(target.as_str()))
                || !unique.insert((source, target))
            {
                return Err(DatabaseError::InvalidInput("invalid structure edge".into()));
            }
        }
        for parent in parents {
            if parent.metadata["type"].as_str() != Some("topic")
                || parent.metadata["version"].as_u64() != Some(1)
                || !edges.iter().any(|(source, _)| source == &parent.id)
            {
                return Err(DatabaseError::InvalidInput(
                    "invalid structure parent".into(),
                ));
            }
            let vector: Vec<f64> = serde_json::from_value(parent.metadata["embedding"].clone())
                .map_err(|_| DatabaseError::InvalidInput("structure embedding missing".into()))?;
            if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
                return Err(DatabaseError::InvalidInput(
                    "structure embedding invalid".into(),
                ));
            }
        }
        let mut remaining = parent_ids.clone();
        loop {
            let ready: Vec<_> = remaining
                .iter()
                .copied()
                .filter(|id| {
                    !edges
                        .iter()
                        .any(|(source, target)| source == id && remaining.contains(target.as_str()))
                })
                .collect();
            if ready.is_empty() {
                break;
            }
            for id in ready {
                remaining.remove(id);
            }
        }
        if !remaining.is_empty() {
            return Err(DatabaseError::InvalidInput(
                "cyclic structure parents".into(),
            ));
        }
        let graph: Vec<_> = edges
            .iter()
            .map(|(source, target)| (source.clone(), target.clone(), "PARENT".into()))
            .collect();
        self.mutate_memory_graph_transaction(
            access,
            parents,
            &[],
            None,
            Some(cube),
            &[],
            &graph,
            true,
            log_context,
            None,
            Some(children),
        )
        .await
    }
    async fn mutate_memory_graph_transaction(
        &self,
        access: &MemoryAccessContext,
        inserts: &[MemoryEntry],
        changes: &[(String, u64, Option<String>, serde_json::Value)],
        snapshots: Option<&[MemoryEntry]>,
        cube: Option<&str>,
        tasks: &[serde_json::Value],
        edges: &[(String, String, String)],
        log_inserts: bool,
        log_context: Option<&MutationLogContext>,
        fusion: Option<(&[String], &str)>,
        guards: Option<&[MemoryEntry]>,
    ) -> DatabaseResult<()> {
        let trigger = log_context
            .map(|context| context.trigger_source.as_str())
            .unwrap_or("Messages");
        if tasks.len() > 1000
            || (!tasks.is_empty() && cube.is_none())
            || tasks
                .iter()
                .any(|task| task["mem_cube_id"].as_str() != cube)
        {
            return Err(DatabaseError::InvalidInput(
                "invalid mutation followup scope".into(),
            ));
        }
        let mut ids = std::collections::HashSet::new();
        for (id, _, _, metadata) in changes {
            if !ids.insert(id) || !metadata.is_object() {
                return Err(DatabaseError::InvalidInput(
                    "invalid memory revision batch".into(),
                ));
            }
        }
        for entry in inserts {
            entry.validate().map_err(DatabaseError::InvalidInput)?;
            if !ids.insert(&entry.id)
                || !entry.is_authorized_for(access)
                || entry.deleted_at.is_some()
            {
                return Err(DatabaseError::InvalidInput(
                    "invalid memory insertion or access denied".into(),
                ));
            }
        }
        let mut transaction = begin_write_transaction(&self.pool).await?;
        if let Some(cube) = cube {
            let role: Option<String> = sqlx::query_scalar(
                "SELECT role FROM memos_users WHERE workspace=? AND user_id=? AND is_active=1",
            )
            .bind(&access.workspace_id)
            .bind(&access.user_id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(DatabaseError::Sqlite)?;
            if !access.system && role.is_none() {
                return Err(DatabaseError::InvalidInput(
                    "memory cube user inactive".into(),
                ));
            }
            let elevated = access.system || matches!(role.as_deref(), Some("ROOT" | "ADMIN"));
            let allowed:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes c WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1 AND (? OR c.owner_id=? OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=?))")
                .bind(&access.workspace_id).bind(cube).bind(elevated).bind(&access.user_id).bind(&access.user_id)
                .fetch_one(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
            if allowed == 0 {
                return Err(DatabaseError::InvalidInput(
                    "memory cube access denied".into(),
                ));
            }
            if inserts
                .iter()
                .any(|entry| entry.metadata["mem_cube_id"].as_str() != Some(cube))
            {
                return Err(DatabaseError::InvalidInput(
                    "memory insertion cube mismatch".into(),
                ));
            }
        }
        if let Some(guards) = guards {
            for expected in guards {
                let actual = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
                    .bind(&expected.id)
                    .fetch_optional(&mut *transaction)
                    .await
                    .map_err(DatabaseError::Sqlite)?
                    .ok_or_else(|| {
                        DatabaseError::InvalidInput("structure source unavailable".into())
                    })?
                    .try_into_memory()?;
                if !actual.is_authorized_for(access)
                    || !actual.is_recallable()
                    || actual.metadata["mem_cube_id"].as_str() != cube
                    || actual.value != expected.value
                    || actual.metadata != expected.metadata
                    || actual.thread_id != expected.thread_id
                    || actual.scope != expected.scope
                    || actual.owner_user_id != expected.owner_user_id
                    || actual.owner_agent_id != expected.owner_agent_id
                    || actual.updated_at != expected.updated_at
                    || actual.embedding_model != expected.embedding_model
                    || actual.embedding_version != expected.embedding_version
                {
                    return Err(DatabaseError::InvalidInput(
                        "structure source snapshot conflict or access denied".into(),
                    ));
                }
                let linked:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges WHERE relation='PARENT' AND (source_id=? OR target_id=?)").bind(&expected.id).bind(&expected.id).fetch_one(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
                if linked != 0 {
                    return Err(DatabaseError::InvalidInput(
                        "structure source already organized".into(),
                    ));
                }
            }
        }
        let mut revision_events = Vec::new();
        if guards.is_none()
            && (fusion.is_some()
                || inserts.iter().any(|entry| {
                    matches!(
                        entry.metadata["memory_type"].as_str(),
                        Some("LongTermMemory" | "UserMemory")
                    )
                }))
        {
            if let Some(cube) = cube {
                Self::mark_structure_dirty_in_transaction(&mut transaction, access, cube).await?;
            }
        }
        for entry in inserts {
            Self::receipt_skill_publications(&mut transaction, access, entry, &entry.id).await?;
            sqlx::query("INSERT INTO memories (id,thread_id,scope,key,value,created_at,updated_at,accessed_at,expires_at,source,workspace_id,owner_user_id,owner_agent_id,deleted_at,deleted_by,deletion_reason,embedding_model,embedding_version,embedding_dimension,embedding_normalized,metadata_json) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
                .bind(&entry.id).bind(entry.thread_id.as_str()).bind(entry.scope.as_str()).bind(&entry.key).bind(&entry.value)
                .bind(entry.created_at).bind(entry.updated_at).bind(entry.accessed_at).bind(entry.expires_at.unwrap_or(0)).bind(&entry.source)
                .bind(&entry.workspace_id).bind(&entry.owner_user_id).bind(&entry.owner_agent_id).bind(entry.deleted_at).bind(&entry.deleted_by).bind(&entry.deletion_reason)
                .bind(&entry.embedding_model).bind(&entry.embedding_version).bind(entry.embedding_dimension.map(i64::from)).bind(i64::from(entry.embedding_normalized)).bind(entry.metadata.to_string())
                .execute(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
            if log_inserts && cube.is_some() {
                let merged = entry.metadata["info"]["merged_from"]
                    .as_str()
                    .is_some_and(|id| !id.is_empty())
                    || entry.metadata["info"]["merged_from"]
                        .as_array()
                        .is_some_and(|ids| !ids.is_empty());
                revision_events.push(serde_json::json!({"log_source":"KNOWLEDGE_BASE_LOG","trigger_source":trigger,"operation":if merged{"UPDATE"}else{"ADD"},"memory_id":entry.id,"content":entry.value,"original_content":null,"source_doc_id":entry.metadata["file_ids"].as_array().and_then(|ids|ids.first()),"version":entry.metadata["version"]}));
            }
        }
        for (id, expected_version, content, patch) in changes {
            let row = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
                .bind(id)
                .fetch_optional(&mut *transaction)
                .await
                .map_err(DatabaseError::Sqlite)?
                .ok_or_else(|| {
                    DatabaseError::InvalidInput("memory revision target unavailable".into())
                })?;
            let entry = row.try_into_memory()?;
            if cube.is_some_and(|cube| entry.metadata["mem_cube_id"].as_str() != Some(cube)) {
                return Err(DatabaseError::InvalidInput(
                    "memory revision cube mismatch".into(),
                ));
            }
            if !entry.is_authorized_for(access) {
                return Err(DatabaseError::InvalidInput(
                    "memory revision conflict or access denied".into(),
                ));
            }
            if let Some(snapshots) = snapshots {
                let matches: Vec<_> = snapshots.iter().filter(|old| old.id == *id).collect();
                if matches.len() != 1
                    || matches[0].value != entry.value
                    || matches[0].metadata != entry.metadata
                {
                    return Err(DatabaseError::InvalidInput(
                        "memory recall snapshot changed".into(),
                    ));
                }
            }
            if entry.metadata["version"].as_u64().unwrap_or(1) != *expected_version {
                return Err(DatabaseError::InvalidInput(
                    "memory revision conflict or access denied".into(),
                ));
            }
            let mut metadata = entry.metadata.clone();
            if content.as_ref().is_some_and(|value| value != &entry.value)
                && patch.get("embedding").is_none()
            {
                metadata.as_object_mut().unwrap().remove("embedding");
            }
            for (key, value) in patch.as_object().unwrap() {
                if !matches!(key.as_str(), "version" | "history") {
                    metadata[key] = value.clone();
                }
            }
            let now = chrono::Utc::now();
            let mut history = entry.metadata["history"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            history.push(serde_json::json!({"version":expected_version,"memory":entry.value,"created_at":now.to_rfc3339(),"update_type":if content.is_some(){"update"}else{"delete"}}));
            metadata["history"] = serde_json::json!(history);
            metadata["version"] =
                serde_json::json!(expected_version.checked_add(1).ok_or_else(|| {
                    DatabaseError::InvalidInput("memory revision overflow".into())
                })?);
            metadata["status"] = if content.is_some() {
                match patch.get("status") {
                    None => "activated",
                    Some(serde_json::Value::String(status))
                        if matches!(status.as_str(), "activated" | "archived") =>
                    {
                        status.as_str()
                    }
                    _ => {
                        return Err(DatabaseError::InvalidInput(
                            "invalid memory revision status".into(),
                        ));
                    }
                }
            } else {
                "deleted"
            }
            .into();
            let mut descriptor: Option<(String, String, i64)> = None;
            if content.as_ref() == Some(&entry.value) && patch.get("embedding").is_none() {
                if let (Some(model), Some(version), Some(dimension)) = (
                    &entry.embedding_model,
                    &entry.embedding_version,
                    entry.embedding_dimension,
                ) {
                    descriptor = Some((model.clone(), version.clone(), i64::from(dimension)));
                }
            }
            if content.is_some() && patch.get("embedding").is_some() {
                let vector: Vec<f64> =
                    serde_json::from_value(patch["embedding"].clone()).map_err(|_| {
                        DatabaseError::InvalidInput("invalid revision embedding".into())
                    })?;
                if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
                    return Err(DatabaseError::InvalidInput(
                        "invalid revision embedding".into(),
                    ));
                }
                match (patch.get("embedding_model"), patch.get("embedding_version")) {
                    (None, None) => {}
                    (
                        Some(serde_json::Value::String(model)),
                        Some(serde_json::Value::String(version)),
                    ) if !model.is_empty() && !version.is_empty() => {
                        descriptor = Some((
                            model.clone(),
                            version.clone(),
                            i64::try_from(vector.len()).map_err(|_| {
                                DatabaseError::InvalidInput("embedding dimension overflow".into())
                            })?,
                        ));
                    }
                    _ => {
                        return Err(DatabaseError::InvalidInput(
                            "incomplete revision embedding identity".into(),
                        ));
                    }
                }
            }
            if descriptor.is_none() {
                metadata.as_object_mut().unwrap().remove("embedding_model");
                metadata
                    .as_object_mut()
                    .unwrap()
                    .remove("embedding_version");
            }
            let result=sqlx::query("UPDATE memories SET value=?, metadata_json=?, updated_at=?, deleted_at=?, embedding_model=?, embedding_version=?, embedding_dimension=?, embedding_normalized=0 WHERE id=? AND metadata_json=? AND deleted_at IS NULL")
                .bind(content.as_ref().unwrap_or(&entry.value)).bind(metadata.to_string()).bind(now.timestamp())
                .bind(if content.is_none(){Some(now.timestamp())}else{None})
                .bind(descriptor.as_ref().map(|d|&d.0)).bind(descriptor.as_ref().map(|d|&d.1)).bind(descriptor.as_ref().map(|d|d.2))
                .bind(id).bind(entry.metadata.to_string())
                .execute(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
            if result.rows_affected() != 1 {
                return Err(DatabaseError::InvalidInput(
                    "memory revision conflict".into(),
                ));
            }
            if cube.is_some() {
                revision_events.push(serde_json::json!({"log_source":"KNOWLEDGE_BASE_LOG","trigger_source":trigger,
                    "operation":if content.is_some(){"UPDATE"}else{"DELETE"},"memory_id":id,
                    "content":content,"original_content":entry.value,
                    "source_doc_id":entry.metadata["file_ids"].as_array().and_then(|ids|ids.first()),
                    "previous_version":expected_version,"version":metadata["version"]}));
            }
        }
        if let Some(cube) = cube.filter(|_| !revision_events.is_empty()) {
            let user = access
                .user_id
                .as_deref()
                .filter(|user| !user.is_empty())
                .ok_or_else(|| {
                    DatabaseError::InvalidInput(
                        "revision events require an authenticated user".into(),
                    )
                })?;
            let event_id = uuid::Uuid::now_v7().to_string();
            let event = serde_json::json!({"item_id":event_id,"task_id":log_context.and_then(|context|context.task_id.as_deref()),"user_id":user,"mem_cube_id":cube,
                "label":"knowledgeBaseUpdate","from_memory_type":"UserInput","to_memory_type":"LongTermMemory",
                "log_content":format!("Knowledge Base Memory Update: {} changes.",revision_events.len()),
                "memory_len":revision_events.len(),"memcube_log_content":revision_events,"metadata":null,
                "timestamp":chrono::Utc::now().to_rfc3339()});
            // Persist the authoritative preimage and mutation event together:
            // failed later revisions cannot leak successful-looking logs.
            sqlx::query("INSERT INTO memos_event_logs(workspace,user_id,cube_id,event_id,payload) VALUES(?,?,?,?,?)")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(event_id).bind(event.to_string())
                .execute(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
        }
        for task in tasks {
            Self::enqueue_scheduler_task_in_transaction(&mut transaction, access, task).await?;
        }
        if let Some((sources, target)) = fusion {
            let mut originals = std::collections::BTreeSet::new();
            for source in sources {
                let rows:Vec<(String,String,String)>=sqlx::query_as("SELECT source_id,target_id,relation FROM memory_edges WHERE source_id=? OR target_id=?")
                    .bind(source).bind(source).fetch_all(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
                originals.extend(rows);
            }
            for (source, destination, relation) in originals {
                let next_source = if sources.contains(&source) {
                    target
                } else {
                    source.as_str()
                };
                let next_target = if sources.contains(&destination) {
                    target
                } else {
                    destination.as_str()
                };
                if next_source == next_target {
                    continue;
                }
                for id in [next_source, next_target] {
                    let entry = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
                        .bind(id)
                        .fetch_one(&mut *transaction)
                        .await
                        .map_err(DatabaseError::Sqlite)?
                        .try_into_memory()?;
                    // Historical archived peers remain valid graph endpoints;
                    // tombstones, expiry and ACL/cube mismatches never do.
                    if !entry.is_acl_authorized_for(access)
                        || entry.deleted_at.is_some()
                        || entry.is_expired()
                        || cube.is_some_and(|cube| {
                            entry.metadata["mem_cube_id"].as_str() != Some(cube)
                        })
                    {
                        return Err(DatabaseError::InvalidInput(
                            "fusion inherited endpoint unavailable".into(),
                        ));
                    }
                }
                let exists:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges WHERE relation=? AND ((source_id=? AND target_id=?) OR (source_id=? AND target_id=?))")
                    .bind(&relation).bind(next_source).bind(next_target).bind(next_target).bind(next_source).fetch_one(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
                if exists == 0 {
                    sqlx::query(
                        "INSERT INTO memory_edges(source_id,target_id,relation) VALUES(?,?,?)",
                    )
                    .bind(next_source)
                    .bind(next_target)
                    .bind(&relation)
                    .execute(&mut *transaction)
                    .await
                    .map_err(DatabaseError::Sqlite)?;
                }
            }
            for source in sources {
                sqlx::query("INSERT INTO memory_edges(source_id,target_id,relation) VALUES(?,?,'MERGED_TO')").bind(source).bind(target).execute(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
            }
        }
        for (source, target, relation) in edges {
            if !matches!(
                relation.as_str(),
                "RELATED"
                    | "PARENT"
                    | "MATERIAL"
                    | "SUMMARY"
                    | "FOLLOWING"
                    | "PRECEDING"
                    | "MERGED_TO"
            ) {
                return Err(DatabaseError::InvalidInput(
                    "invalid mutation graph relation".into(),
                ));
            }
            for id in [source, target] {
                let entry = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
                    .bind(id)
                    .fetch_optional(&mut *transaction)
                    .await
                    .map_err(DatabaseError::Sqlite)?
                    .ok_or_else(|| {
                        DatabaseError::InvalidInput("mutation graph endpoint missing".into())
                    })?
                    .try_into_memory()?;
                if !entry.is_authorized_for(access)
                    || entry.deleted_at.is_some()
                    || cube.is_some_and(|cube| entry.metadata["mem_cube_id"].as_str() != Some(cube))
                {
                    return Err(DatabaseError::InvalidInput(
                        "mutation graph endpoint unavailable".into(),
                    ));
                }
            }
            sqlx::query(
                "INSERT OR IGNORE INTO memory_edges(source_id,target_id,relation) VALUES(?,?,?)",
            )
            .bind(source)
            .bind(target)
            .bind(relation)
            .execute(&mut *transaction)
            .await
            .map_err(DatabaseError::Sqlite)?;
        }
        transaction.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }
    /// Reload canonical content immediately before dispatch; missing rows mean deletion.
    pub async fn vector_job_memory(
        &self,
        access: &MemoryAccessContext,
        id: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        let row = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
        let entry = row.map(MemoryRow::try_into_memory).transpose()?;
        if entry
            .as_ref()
            .is_some_and(|entry| !entry.is_acl_authorized_for(access))
        {
            return Err(DatabaseError::InvalidInput(
                "synchronization ownership changed".into(),
            ));
        }
        Ok(entry)
    }

    /// Read the newest authorized record for a key, including another session
    /// when the access context explicitly allows cross-session visibility.
    pub async fn read_memory_authorized_any_session(
        &self,
        access: &MemoryAccessContext,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        let Some(candidate) = self
            .list_memories_authorized(access)
            .await?
            .into_iter()
            .find(|entry| entry.key == key)
        else {
            return Ok(None);
        };
        self.read_memory_authorized(access, &candidate.thread_id, key)
            .await
    }
    /// Commit generated vectors only while the source record still matches and is authorized.
    pub async fn update_memory_embedding(
        &self,
        access: &MemoryAccessContext,
        id: &str,
        expected_value: &str,
        model: &str,
        version: &str,
        vector: &[f64],
    ) -> DatabaseResult<bool> {
        if vector.is_empty() || vector.iter().any(|v| !v.is_finite()) {
            return Err(DatabaseError::InvalidInput(
                "embedding must contain finite values".into(),
            ));
        }
        let mut transaction = begin_write_transaction(&self.pool).await?;
        let row = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
            .bind(id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(DatabaseError::Sqlite)?;
        let Some(row) = row else {
            return Ok(false);
        };
        let entry = row.try_into_memory()?;
        if !entry.is_authorized_for(access) || entry.value != expected_value {
            return Ok(false);
        }
        let mut metadata = entry.metadata;
        metadata["embedding"] = serde_json::json!(vector);
        metadata["embedding_model"] = serde_json::json!(model);
        metadata["embedding_version"] = serde_json::json!(version);
        metadata["embedding_dimension"] = serde_json::json!(vector.len());
        let updated=sqlx::query("UPDATE memories SET metadata_json=?, embedding_model=?, embedding_version=?, embedding_dimension=?, embedding_normalized=0 WHERE id=? AND value=? AND deleted_at IS NULL")
            .bind(metadata.to_string()).bind(model).bind(version).bind(vector.len() as i64).bind(id).bind(expected_value).execute(&mut *transaction).await.map_err(DatabaseError::Sqlite)?.rows_affected()>0;
        transaction.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(updated)
    }
    /// Create a new SQLite memory store.
    pub async fn new(db_path: impl AsRef<std::path::Path>) -> DatabaseResult<Self> {
        let thread_store = SqliteThreadStore::new(db_path).await?;
        Ok(Self {
            pool: thread_store.pool().clone(),
        })
    }

    /// Create from existing pool.
    pub fn from_pool(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Ensure a canonical session row exists before storing session-owned memory.
    pub async fn ensure_session(
        &self,
        session_id: &SessionId,
        workspace: &std::path::Path,
    ) -> DatabaseResult<()> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "INSERT OR IGNORE INTO threads (id, name, created_at, updated_at, working_dir, model, status, message_count, metadata_json) VALUES (?, '', ?, ?, ?, '', 'active', 0, '{}')",
        )
        .bind(session_id.as_str())
        .bind(now)
        .bind(now)
        .bind(workspace.to_string_lossy().as_ref())
        .execute(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;
        Ok(())
    }

    /// Permanently remove memories owned by a deleted session. Workspace,
    /// user, and agent memories are intentionally preserved. The delete
    /// trigger keeps vector cleanup durable for any remote index.
    pub async fn delete_session_memories(&self, session_id: &SessionId) -> DatabaseResult<u64> {
        let mut tx = begin_write_transaction(&self.pool).await?;
        sqlx::query("DELETE FROM memory_edges WHERE source_id IN (SELECT id FROM memories WHERE thread_id=? AND scope='session') OR target_id IN (SELECT id FROM memories WHERE thread_id=? AND scope='session')")
            .bind(session_id.as_str())
            .bind(session_id.as_str())
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
        let result = sqlx::query("DELETE FROM memories WHERE thread_id=? AND scope='session'")
            .bind(session_id.as_str())
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(result.rows_affected())
    }
}

#[async_trait]
impl MemoryStore for SqliteMemoryStore {
    async fn save_memory(&self, memory: MemoryEntry) -> DatabaseResult<()> {
        let mut memory = memory;
        memory.validate().map_err(DatabaseError::InvalidInput)?;
        let mut transaction = begin_write_transaction(&self.pool).await?;
        let by_id = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
            .bind(&memory.id)
            .fetch_optional(&mut *transaction)
            .await
            .map_err(DatabaseError::Sqlite)?
            .map(MemoryRow::try_into_memory)
            .transpose()?;
        if by_id.as_ref().is_some_and(|old| {
            old.workspace_id != memory.workspace_id
                || old.owner_user_id != memory.owner_user_id
                || old.owner_agent_id != memory.owner_agent_id
                || old.thread_id != memory.thread_id
                || old.scope != memory.scope
                || old.key != memory.key
                || old
                    .metadata
                    .get("mem_cube_id")
                    .and_then(serde_json::Value::as_str)
                    != memory
                        .metadata
                        .get("mem_cube_id")
                        .and_then(serde_json::Value::as_str)
        }) {
            return Err(DatabaseError::InvalidInput(
                "memory write cannot change record ownership or cube".into(),
            ));
        }
        // The logical identity includes scope, ownership and cube, not just
        // session/key. A session and workspace record may intentionally share
        // a key while retaining independent lifecycle and ACL semantics.
        let identity: Option<(String,)> = sqlx::query_as("SELECT id FROM memories WHERE thread_id=? AND scope=? AND key=? AND workspace_id=? AND owner_user_id IS ? AND owner_agent_id IS ? AND json_extract(metadata_json,'$.mem_cube_id') IS ? ORDER BY updated_at DESC LIMIT 1")
            .bind(memory.thread_id.as_str()).bind(memory.scope.as_str()).bind(&memory.key).bind(&memory.workspace_id)
            .bind(&memory.owner_user_id).bind(&memory.owner_agent_id)
            .bind(memory.metadata.get("mem_cube_id").and_then(serde_json::Value::as_str))
            .fetch_optional(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
        if let Some((ref id,)) = identity {
            let old: (String, String) =
                sqlx::query_as("SELECT value, metadata_json FROM memories WHERE id = ?")
                    .bind(id)
                    .fetch_one(&mut *transaction)
                    .await
                    .map_err(DatabaseError::Sqlite)?;
            if old.0 != memory.value {
                let old_metadata: serde_json::Value = serde_json::from_str(&old.1)
                    .map_err(|error| DatabaseError::InvalidInput(error.to_string()))?;
                let mut merged = old_metadata.as_object().cloned().unwrap_or_default();
                for (key, value) in memory.metadata.as_object().unwrap() {
                    merged.insert(key.clone(), value.clone());
                }
                memory.metadata = serde_json::Value::Object(merged);
                let version = old_metadata
                    .get("version")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(1);
                let mut history = old_metadata
                    .get("history")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                history.push(serde_json::json!({"version":version,"memory":old.0,"update_type":"unrelated","created_at":chrono::Utc::now().to_rfc3339()}));
                memory.metadata["history"] = serde_json::json!(history);
                memory.metadata["version"] = serde_json::json!(version.saturating_add(1));
            } else {
                let mut old_metadata: serde_json::Value = serde_json::from_str(&old.1)
                    .map_err(|error| DatabaseError::InvalidInput(error.to_string()))?;
                for (key, value) in memory.metadata.as_object().unwrap() {
                    if !matches!(key.as_str(), "version" | "history") {
                        old_metadata[key] = value.clone();
                    }
                }
                memory.metadata = old_metadata;
            }
        }
        let id = identity
            .map(|row| row.0)
            .unwrap_or_else(|| memory.id.clone());
        let scope = memory.scope.as_str();
        let expires_at = memory.expires_at.unwrap_or(0);

        sqlx::query(
            r#"
            INSERT INTO memories (
                id, thread_id, scope, key, value, created_at, updated_at, accessed_at,
                expires_at, source, workspace_id, owner_user_id, owner_agent_id,
                deleted_at, deleted_by, deletion_reason, embedding_model,
                embedding_version, embedding_dimension, embedding_normalized, metadata_json
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id) DO UPDATE SET
                scope=excluded.scope, value=excluded.value, updated_at=excluded.updated_at,
                expires_at=excluded.expires_at, source=excluded.source,
                workspace_id=excluded.workspace_id, owner_user_id=excluded.owner_user_id,
                owner_agent_id=excluded.owner_agent_id, deleted_at=excluded.deleted_at,
                deleted_by=excluded.deleted_by, deletion_reason=excluded.deletion_reason,
                embedding_model=excluded.embedding_model, embedding_version=excluded.embedding_version,
                embedding_dimension=excluded.embedding_dimension, embedding_normalized=excluded.embedding_normalized, metadata_json=excluded.metadata_json

            "#,
        )
        .bind(&id)
        .bind(memory.thread_id.as_str())
        .bind(scope)
        .bind(&memory.key)
        .bind(&memory.value)
        .bind(memory.created_at)
        .bind(memory.updated_at)
        .bind(memory.accessed_at)
        .bind(expires_at)
        .bind(&memory.source)
        .bind(&memory.workspace_id)
        .bind(&memory.owner_user_id)
        .bind(&memory.owner_agent_id)
        .bind(memory.deleted_at)
        .bind(&memory.deleted_by)
        .bind(&memory.deletion_reason)
        .bind(&memory.embedding_model)
        .bind(&memory.embedding_version)
        .bind(memory.embedding_dimension.map(i64::from))
        .bind(i64::from(memory.embedding_normalized))
        .bind(memory.metadata.to_string())
        .execute(&mut *transaction)
        .await
        .map_err(DatabaseError::Sqlite)?;

        transaction.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }

    async fn read_memory(
        &self,
        thread_id: &SessionId,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        let row = sqlx::query_as::<_, MemoryRow>(
            "SELECT * FROM memories WHERE thread_id = ? AND key = ? ORDER BY updated_at DESC, id ASC",
        )
        .bind(thread_id.as_str())
        .bind(key)
        .fetch_optional(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        Ok(row
            .map(MemoryRow::try_into_memory)
            .transpose()?
            .filter(MemoryEntry::is_recallable))
    }

    async fn list_memories(&self, thread_id: &SessionId) -> DatabaseResult<Vec<MemoryEntry>> {
        let rows = sqlx::query_as::<_, MemoryRow>(
            "SELECT * FROM memories WHERE thread_id = ? ORDER BY created_at DESC",
        )
        .bind(thread_id.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        rows.into_iter()
            .map(MemoryRow::try_into_memory)
            .filter_map(|entry| match entry {
                Ok(entry) if entry.is_recallable() => Some(Ok(entry)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect()
    }

    async fn delete_memory(&self, thread_id: &SessionId, key: &str) -> DatabaseResult<()> {
        let now = chrono::Utc::now().timestamp();
        sqlx::query(
            "UPDATE memories SET metadata_json = json_set(metadata_json, '$.status', 'deleted'), deleted_at = ?, deleted_by = 'system', deletion_reason = 'delete_memory', updated_at = ? WHERE thread_id = ? AND key = ? AND deleted_at IS NULL",
        )
            .bind(now)
            .bind(now)
            .bind(thread_id.as_str())
            .bind(key)
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;

        Ok(())
    }

    async fn list_memories_by_scope(&self, scope: MemoryScope) -> DatabaseResult<Vec<MemoryEntry>> {
        let rows = sqlx::query_as::<_, MemoryRow>(
            "SELECT * FROM memories WHERE scope = ? ORDER BY created_at DESC",
        )
        .bind(scope.as_str())
        .fetch_all(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;

        rows.into_iter()
            .map(MemoryRow::try_into_memory)
            .filter_map(|entry| match entry {
                Ok(entry) if entry.is_recallable() => Some(Ok(entry)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect()
    }

    async fn clear_expired(&self) -> DatabaseResult<u64> {
        let now = chrono::Utc::now().timestamp();
        // Expiry is an active forgetting operation.  Keep edge removal and
        // row deletion in the same write transaction so a concurrent recall
        // cannot observe dangling graph links.  The DELETE trigger also
        // advances the vector outbox generation for each forgotten node.
        let mut tx = begin_write_transaction(&self.pool).await?;
        let ids: Vec<String> =
            sqlx::query_scalar("SELECT id FROM memories WHERE expires_at > 0 AND expires_at < ?")
                .bind(now)
                .fetch_all(&mut *tx)
                .await
                .map_err(DatabaseError::Sqlite)?;
        for id in &ids {
            sqlx::query("DELETE FROM memory_edges WHERE source_id=? OR target_id=?")
                .bind(id)
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memories WHERE id=?")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(ids.len() as u64)
    }

    async fn read_memory_authorized(
        &self,
        access: &MemoryAccessContext,
        thread_id: &SessionId,
        key: &str,
    ) -> DatabaseResult<Option<MemoryEntry>> {
        let rows = sqlx::query_as::<_, MemoryRow>(
            "SELECT * FROM memories WHERE thread_id = ? AND key = ? ORDER BY updated_at DESC, id ASC",
        )
        .bind(thread_id.as_str())
        .bind(key)
        .fetch_all(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;
        let entry = rows
            .into_iter()
            .map(MemoryRow::try_into_memory)
            .collect::<DatabaseResult<Vec<_>>>()?
            .into_iter()
            .find(|entry| entry.is_authorized_for(access));
        let Some(entry) = entry else { return Ok(None) };
        let now = chrono::Utc::now().timestamp();
        sqlx::query("UPDATE memories SET accessed_at = ? WHERE id = ?")
            .bind(now)
            .bind(&entry.id)
            .execute(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
        let mut entry = entry;
        entry.accessed_at = Some(now);
        Ok(Some(entry))
    }

    async fn list_memories_authorized(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        // Apply the cheap, canonical ownership predicates in SQL first. The
        // full MemoryAccessContext check below still enforces session scope,
        // expiry, and the exact ACL semantics.
        let rows = if access.system {
            sqlx::query_as::<_, MemoryRow>(
                "SELECT * FROM memories ORDER BY created_at DESC, updated_at DESC, id ASC",
            )
            .fetch_all(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?
        } else {
            sqlx::query_as::<_, MemoryRow>(
                "SELECT * FROM memories WHERE (workspace_id=? OR ? OR workspace_id='') AND (owner_user_id IS NULL OR owner_user_id=?) AND (owner_agent_id IS NULL OR owner_agent_id=?) AND (? OR scope!='session' OR thread_id=?) AND deleted_at IS NULL AND (expires_at IS NULL OR expires_at=0 OR expires_at>?) ORDER BY created_at DESC, updated_at DESC, id ASC",
            )
            .bind(&access.workspace_id)
            .bind(access.allow_cross_workspace)
            .bind(&access.user_id)
            .bind(&access.agent_id)
            .bind(access.allow_cross_session)
            .bind(&access.session_id)
            .bind(chrono::Utc::now().timestamp())
            .fetch_all(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)?
        };
        rows.into_iter()
            .map(MemoryRow::try_into_memory)
            .filter_map(|entry| match entry {
                Ok(entry) if entry.is_authorized_for(access) => Some(Ok(entry)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect()
    }

    async fn tombstone_memory(
        &self,
        access: &MemoryAccessContext,
        thread_id: &SessionId,
        key: &str,
        reason: &str,
    ) -> DatabaseResult<bool> {
        if reason.trim().is_empty() {
            return Err(DatabaseError::InvalidInput(
                "memory deletion reason cannot be empty".to_string(),
            ));
        }
        let Some(target) = self.read_memory_authorized(access, thread_id, key).await? else {
            return Ok(false);
        };
        let actor = access
            .agent_id
            .as_deref()
            .or(access.user_id.as_deref())
            .unwrap_or("system");
        let now = chrono::Utc::now().timestamp();
        let result = sqlx::query("UPDATE memories SET metadata_json = json_set(metadata_json, '$.status', 'deleted'), deleted_at = ?, deleted_by = ?, deletion_reason = ?, updated_at = ? WHERE id = ? AND deleted_at IS NULL")
            .bind(now).bind(actor).bind(reason).bind(now).bind(&target.id)
            .execute(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        Ok(result.rows_affected() > 0)
    }

    async fn export_memories(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<MemoryExportBundle> {
        let rows =
            sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories ORDER BY created_at DESC")
                .fetch_all(&self.pool)
                .await
                .map_err(DatabaseError::Sqlite)?;
        let entries = rows
            .into_iter()
            .map(MemoryRow::try_into_memory)
            .filter_map(|entry| match entry {
                Ok(entry) if !entry.is_expired() && entry.is_acl_authorized_for(access) => {
                    Some(Ok(entry))
                }
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect::<DatabaseResult<Vec<_>>>()?;
        Ok(MemoryExportBundle {
            schema_version: MemoryExportBundle::SCHEMA_VERSION,
            source_workspace_id: access.workspace_id.clone(),
            exported_at: chrono::Utc::now().timestamp(),
            entries,
        })
    }

    async fn import_memories(
        &self,
        access: &MemoryAccessContext,
        bundle: MemoryExportBundle,
        policy: MemoryImportPolicy,
    ) -> DatabaseResult<u64> {
        let entries = validate_memory_import(access, bundle, policy)?;
        let mut transaction = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        let mut count = 0u64;
        for memory in entries {
            let scope = memory.scope.as_str();
            sqlx::query("INSERT OR REPLACE INTO memories (id, thread_id, scope, key, value, created_at, updated_at, accessed_at, expires_at, source, workspace_id, owner_user_id, owner_agent_id, deleted_at, deleted_by, deletion_reason, embedding_model, embedding_version, embedding_dimension, embedding_normalized, metadata_json) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)")
                .bind(&memory.id).bind(memory.thread_id.as_str()).bind(scope).bind(&memory.key).bind(&memory.value)
                .bind(memory.created_at).bind(memory.updated_at).bind(memory.accessed_at).bind(memory.expires_at.unwrap_or(0))
                .bind(&memory.source).bind(&memory.workspace_id).bind(&memory.owner_user_id).bind(&memory.owner_agent_id)
                .bind(memory.deleted_at).bind(&memory.deleted_by).bind(&memory.deletion_reason).bind(&memory.embedding_model)
                .bind(&memory.embedding_version).bind(memory.embedding_dimension.map(i64::from)).bind(i64::from(memory.embedding_normalized))
                .bind(memory.metadata.to_string())
                .execute(&mut *transaction).await.map_err(DatabaseError::Sqlite)?;
            count += 1;
        }
        transaction.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(count)
    }
}

pub(crate) fn validate_memory_import(
    access: &MemoryAccessContext,
    bundle: MemoryExportBundle,
    policy: MemoryImportPolicy,
) -> DatabaseResult<Vec<MemoryEntry>> {
    if bundle.schema_version != MemoryExportBundle::SCHEMA_VERSION {
        return Err(DatabaseError::InvalidInput(format!(
            "unsupported memory bundle version {}",
            bundle.schema_version
        )));
    }
    if policy == MemoryImportPolicy::SameWorkspaceOnly
        && bundle.source_workspace_id != access.workspace_id
    {
        return Err(DatabaseError::InvalidInput(
            "cross-workspace memory import requires an explicit remap or preserve policy"
                .to_string(),
        ));
    }
    if policy == MemoryImportPolicy::PreserveSourceWorkspace
        && !access.allow_cross_workspace
        && !access.system
    {
        return Err(DatabaseError::InvalidInput(
            "preserving a foreign memory workspace requires cross-workspace permission".to_string(),
        ));
    }
    let mut entries = bundle.entries;
    for entry in &mut entries {
        entry.validate().map_err(DatabaseError::InvalidInput)?;
        if policy != MemoryImportPolicy::RemapToCurrentWorkspace
            && !entry.is_acl_authorized_for(access)
        {
            return Err(DatabaseError::InvalidInput(
                "memory import record is outside the authorized ownership scope".into(),
            ));
        }
        if entry.is_expired() {
            return Err(DatabaseError::InvalidInput(format!(
                "memory bundle contains inactive record {}",
                entry.id
            )));
        }
        if policy == MemoryImportPolicy::RemapToCurrentWorkspace {
            entry.workspace_id = access.workspace_id.clone();
            entry.source = format!("import:{}", bundle.source_workspace_id);
            entry.owner_user_id = access.user_id.clone();
            entry.owner_agent_id = access.agent_id.clone();
            if let Some(session_id) = access.session_id.as_deref() {
                entry.thread_id = SessionId::new(session_id.to_string()).map_err(|error| {
                    DatabaseError::InvalidInput(format!(
                        "invalid target memory session id `{session_id}`: {error}"
                    ))
                })?;
            }
        }
    }
    Ok(entries)
}

// sqlx 的行类型

#[derive(sqlx::FromRow)]
struct ThreadRow {
    id: String,
    name: Option<String>,
    created_at: i64,
    updated_at: i64,
    working_dir: String,
    model: Option<String>,
    status: String,
    message_count: i64,
    goal_id: Option<String>,
    parent_thread_id: Option<String>,
    metadata_json: Option<String>,
}

impl ThreadRow {
    fn try_into_metadata(self) -> DatabaseResult<ThreadMetadata> {
        let id = SessionId::new(self.id.clone()).map_err(|error| {
            DatabaseError::InvalidInput(format!("invalid threads.id `{}`: {error}", self.id))
        })?;
        let status = ThreadStatus::from_str(&self.status).ok_or_else(|| {
            DatabaseError::InvalidInput(format!(
                "invalid threads.status `{}` for thread {}",
                self.status, self.id
            ))
        })?;
        let message_count = u64::try_from(self.message_count).map_err(|_| {
            DatabaseError::InvalidInput(format!(
                "negative threads.message_count {} for thread {}",
                self.message_count, self.id
            ))
        })?;
        let parent_thread_id = self
            .parent_thread_id
            .filter(|value| !value.is_empty())
            .map(|value| {
                SessionId::new(value.clone()).map_err(|error| {
                    DatabaseError::InvalidInput(format!(
                        "invalid threads.parent_thread_id `{value}` for thread {}: {error}",
                        self.id
                    ))
                })
            })
            .transpose()?;
        let metadata = self
            .metadata_json
            .map(|value| {
                serde_json::from_str(&value).map_err(|error| {
                    DatabaseError::InvalidInput(format!(
                        "invalid threads.metadata_json for thread {}: {error}",
                        self.id
                    ))
                })
            })
            .transpose()?
            .unwrap_or_default();
        Ok(ThreadMetadata {
            id,
            name: self.name,
            created_at: self.created_at,
            updated_at: self.updated_at,
            working_dir: PathBuf::from(self.working_dir),
            model: self.model,
            status,
            message_count,
            goal_id: self.goal_id,
            parent_thread_id,
            metadata,
        })
    }
}

#[derive(sqlx::FromRow)]
struct GoalRow {
    id: String,
    thread_id: String,
    description: String,
    status: String,
    created_at: i64,
    updated_at: i64,
    progress: f64,
    parent_goal_id: Option<String>,
    sub_goals_json: Option<String>,
}

impl GoalRow {
    fn try_into_goal(self) -> DatabaseResult<Goal> {
        let thread_id = SessionId::new(self.thread_id.clone()).map_err(|error| {
            DatabaseError::InvalidInput(format!(
                "invalid goals.thread_id `{}` for goal {}: {error}",
                self.thread_id, self.id
            ))
        })?;
        let status = GoalStatus::from_str(&self.status).ok_or_else(|| {
            DatabaseError::InvalidInput(format!(
                "invalid goals.status `{}` for goal {}",
                self.status, self.id
            ))
        })?;
        let sub_goals = self
            .sub_goals_json
            .map(|value| {
                serde_json::from_str(&value).map_err(|error| {
                    DatabaseError::InvalidInput(format!(
                        "invalid goals.sub_goals_json for goal {}: {error}",
                        self.id
                    ))
                })
            })
            .transpose()?
            .unwrap_or_default();
        Ok(Goal {
            id: self.id,
            thread_id,
            description: self.description,
            status,
            created_at: self.created_at,
            updated_at: self.updated_at,
            progress: self.progress,
            parent_goal_id: self.parent_goal_id,
            sub_goals,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(crate) struct MemoryRow {
    id: String,
    thread_id: String,
    scope: String,
    key: String,
    value: String,
    created_at: i64,
    updated_at: i64,
    accessed_at: Option<i64>,
    expires_at: Option<i64>,
    source: String,
    workspace_id: String,
    owner_user_id: Option<String>,
    owner_agent_id: Option<String>,
    deleted_at: Option<i64>,
    deleted_by: Option<String>,
    deletion_reason: Option<String>,
    embedding_model: Option<String>,
    embedding_version: Option<String>,
    embedding_dimension: Option<i64>,
    embedding_normalized: i64,
    metadata_json: String,
}

impl MemoryRow {
    pub(crate) fn try_into_memory(self) -> DatabaseResult<MemoryEntry> {
        let thread_id = SessionId::new(self.thread_id.clone()).map_err(|error| {
            DatabaseError::InvalidInput(format!(
                "invalid memories.thread_id `{}` for memory {}: {error}",
                self.thread_id, self.id
            ))
        })?;
        let scope = MemoryScope::from_str(&self.scope).ok_or_else(|| {
            DatabaseError::InvalidInput(format!(
                "invalid memories.scope `{}` for memory {}",
                self.scope, self.id
            ))
        })?;
        let metadata: serde_json::Value =
            serde_json::from_str(&self.metadata_json).map_err(|error| {
                DatabaseError::InvalidInput(format!("invalid memory metadata: {error}"))
            })?;
        if !metadata.is_object() {
            return Err(DatabaseError::InvalidInput(
                "persisted memory metadata must be an object".into(),
            ));
        }
        Ok(MemoryEntry {
            id: self.id,
            thread_id,
            scope,
            key: self.key,
            value: self.value,
            metadata,
            created_at: self.created_at,
            updated_at: self.updated_at,
            accessed_at: self.accessed_at,
            expires_at: self.expires_at.filter(|value| *value > 0),
            source: self.source,
            workspace_id: self.workspace_id,
            owner_user_id: self.owner_user_id,
            owner_agent_id: self.owner_agent_id,
            deleted_at: self.deleted_at,
            deleted_by: self.deleted_by,
            deletion_reason: self.deletion_reason,
            embedding_model: self.embedding_model,
            embedding_version: self.embedding_version,
            embedding_dimension: self.embedding_dimension.map(|value| value.max(0) as u32),
            embedding_normalized: self.embedding_normalized != 0,
        })
    }
}

#[derive(sqlx::FromRow)]
struct EventRow {
    id: i64,
    thread_id: String,
    kind: String,
    content: String,
    timestamp: i64,
}

impl EventRow {
    fn try_into_event(self) -> DatabaseResult<SessionEvent> {
        let thread_id = SessionId::new(self.thread_id.clone()).map_err(|error| {
            DatabaseError::InvalidInput(format!(
                "invalid session_events.thread_id `{}` for event {}: {error}",
                self.thread_id, self.id
            ))
        })?;
        let kind = EventKind::from_str(&self.kind).ok_or_else(|| {
            DatabaseError::InvalidInput(format!(
                "invalid session_events.kind `{}` for event {}",
                self.kind, self.id
            ))
        })?;
        let content = serde_json::from_str(&self.content).map_err(|error| {
            DatabaseError::InvalidInput(format!(
                "invalid session_events.content for event {}: {error}",
                self.id
            ))
        })?;
        Ok(SessionEvent {
            id: Some(self.id),
            thread_id,
            kind,
            content,
            timestamp: self.timestamp,
        })
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn structure_commit_fences_children_and_rolls_back_late_failures() {
        use crate::{MemoryAccessContext, MemoryEntry, MemoryScope, MemoryStore};
        let dir = tempfile::tempdir().unwrap();
        let store = super::SqliteMemoryStore::new(dir.path().join("structure.sqlite"))
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("structure").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let make = |key: &str| {
            let mut entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("workspace", Some("root".into()), None);
            entry.metadata = serde_json::json!({"version":1,"memory_type":"LongTermMemory","mem_cube_id":"cube","embedding":[1.,0.],"type":"topic"});
            entry
        };
        let mut child = make("child");
        child.metadata["status"] = "activated".into();
        store.save_memory(child.clone()).await.unwrap();
        assert_eq!(
            store
                .structure_optimization_candidates(&access, "cube", "LongTermMemory")
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .structure_optimization_candidates(&access, "cube", "WorkingMemory")
                .await
                .is_err()
        );
        let parent = make("parent");
        let edges = vec![(parent.id.clone(), child.id.clone())];
        let upper = make("upper");
        assert!(
            store
                .commit_structure_nodes(
                    &access,
                    &[parent.clone(), upper.clone()],
                    std::slice::from_ref(&child),
                    "cube",
                    &[
                        (parent.id.clone(), upper.id.clone()),
                        (upper.id.clone(), parent.id.clone())
                    ],
                    None
                )
                .await
                .is_err()
        );
        let mut stale = child.clone();
        stale.value = "stale".into();
        assert!(
            store
                .commit_structure_nodes(
                    &access,
                    std::slice::from_ref(&parent),
                    &[stale],
                    "cube",
                    &edges,
                    None
                )
                .await
                .is_err()
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memories WHERE id=?")
            .bind(&parent.id)
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        sqlx::query("CREATE TRIGGER reject_structure_edge BEFORE INSERT ON memory_edges BEGIN SELECT RAISE(ABORT,'test edge failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .commit_structure_nodes(
                    &access,
                    std::slice::from_ref(&parent),
                    std::slice::from_ref(&child),
                    "cube",
                    &edges,
                    None
                )
                .await
                .is_err()
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memories WHERE id=?")
            .bind(&parent.id)
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_event_logs")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        sqlx::query("DROP TRIGGER reject_structure_edge")
            .execute(&store.pool)
            .await
            .unwrap();
        let ctx = super::MutationLogContext {
            task_id: Some("structure-task".into()),
            trigger_source: "Document".into(),
        };
        store
            .commit_structure_nodes(
                &access,
                std::slice::from_ref(&parent),
                std::slice::from_ref(&child),
                "cube",
                &edges,
                Some(&ctx),
            )
            .await
            .unwrap();
        assert!(
            store
                .structure_optimization_candidates(&access, "cube", "LongTermMemory")
                .await
                .unwrap()
                .is_empty()
        );
        let competing = make("competing");
        assert!(
            store
                .commit_structure_nodes(
                    &access,
                    std::slice::from_ref(&competing),
                    std::slice::from_ref(&child),
                    "cube",
                    &[(competing.id.clone(), child.id.clone())],
                    None
                )
                .await
                .is_err()
        );
        let row = sqlx::query_as::<_, super::MemoryRow>("SELECT * FROM memories WHERE id=?")
            .bind(&child.id)
            .fetch_one(&store.pool)
            .await
            .unwrap()
            .try_into_memory()
            .unwrap();
        assert_eq!(row.value, child.value);
        assert_eq!(row.metadata, child.metadata);
        let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges WHERE source_id=? AND target_id=? AND relation='PARENT'").bind(&parent.id).bind(&child.id).fetch_one(&store.pool).await.unwrap();
        assert_eq!(count, 1);
        let payload: String = sqlx::query_scalar("SELECT payload FROM memos_event_logs")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        let event: serde_json::Value = serde_json::from_str(&payload).unwrap();
        assert_eq!(event["task_id"], "structure-task");
        assert_eq!(
            event["memcube_log_content"][0]["trigger_source"],
            "Document"
        );
    }
    #[tokio::test]
    async fn graph_candidate_snapshots_filter_lifecycle_identity_cube_type_and_vectors() {
        use crate::{MemoryAccessContext, MemoryEntry, MemoryScope, MemoryStore};
        let dir = tempfile::tempdir().unwrap();
        let store = super::SqliteMemoryStore::new(dir.path().join("inputs.sqlite"))
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("inputs").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let make = |key: &str| {
            let mut entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("workspace", Some("root".into()), None);
            entry.metadata = serde_json::json!({"version":1,"memory_type":"LongTermMemory","mem_cube_id":"cube","embedding":[1.,0.]});
            entry
        };
        let source = make("source");
        let matching = make("matching");
        let mut records = vec![source.clone(), matching.clone()];
        let mut foreign = make("foreign");
        foreign.owner_user_id = Some("alice".into());
        records.push(foreign.clone());
        let mut cube = make("other-cube");
        cube.metadata["mem_cube_id"] = "other".into();
        records.push(cube);
        let mut kind = make("other-kind");
        kind.metadata["memory_type"] = "UserMemory".into();
        records.push(kind);
        let mut archived = make("archived");
        archived.metadata["status"] = "archived".into();
        records.push(archived.clone());
        let mut dimensions = make("dimensions");
        dimensions.metadata["embedding"] = serde_json::json!([1.]);
        records.push(dimensions);
        let mut model = make("model").with_embedding("another-model", "v1", 2, false);
        model.metadata["embedding_model"] = "another-model".into();
        records.push(model);
        let mut legacy_model = make("legacy-model");
        legacy_model.metadata["embedding_model"] = "metadata-only-model".into();
        records.push(legacy_model);
        let mut no_vector = make("no-vector");
        no_vector
            .metadata
            .as_object_mut()
            .unwrap()
            .remove("embedding");
        records.push(no_vector);
        for record in records {
            store.save_memory(record).await.unwrap();
        }
        let inputs = store
            .graph_resolution_inputs(&access, "cube", &source.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(inputs.source.id, source.id);
        let ids = inputs
            .candidates
            .iter()
            .map(|entry| entry.id.clone())
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(ids, [source.id.clone(), matching.id.clone()].into());
        store
            .save_memory(source.clone().with_embedding("same-model", "v1", 2, false))
            .await
            .unwrap();
        let mut newer_identity = matching
            .clone()
            .with_embedding("same-model", "v1", 2, false);
        newer_identity.metadata["embedding_model"] = "same-model".into();
        newer_identity.metadata["embedding_version"] = "v1".into();
        store.save_memory(newer_identity).await.unwrap();
        let inputs = store
            .graph_resolution_inputs(&access, "cube", &source.id)
            .await
            .unwrap()
            .unwrap();
        assert!(
            inputs
                .candidates
                .iter()
                .any(|entry| entry.id == matching.id),
            "canonical identity must match despite redundant metadata differences"
        );
        assert!(
            store
                .graph_resolution_inputs(&access, "cube", &foreign.id)
                .await
                .is_err()
        );
        assert!(
            store
                .graph_resolution_inputs(&access, "cube", &archived.id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .graph_resolution_inputs(&access, "cube", "missing")
                .await
                .unwrap()
                .is_none()
        );
    }
    #[tokio::test]
    async fn hard_update_fences_both_inputs_and_rolls_back_audit_failure() {
        use crate::{MemoryAccessContext, MemoryEntry, MemoryScope, MemoryStore};
        let dir = tempfile::tempdir().unwrap();
        let store = super::SqliteMemoryStore::new(dir.path().join("hard.sqlite"))
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("hard").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let make = |key: &str, time: &str| {
            let mut entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("workspace", Some("root".into()), None);
            entry.metadata = serde_json::json!({"version":1,"status":"activated","mem_cube_id":"cube","updated_at":time});
            entry
        };
        let older = make("older", "2026-10-01T00:00:00Z");
        let newer = make("newer", "2026-10-02T08:00:00+08:00");
        for entry in [&older, &newer] {
            store.save_memory(entry.clone()).await.unwrap();
        }
        store
            .add_memory_edge(&access, &older.id, &newer.id, "RELATED")
            .await
            .unwrap();
        assert!(
            store
                .keep_newer_memory_node(&access, &older, &newer, "cube", None)
                .await
                .is_err()
        );
        let mut stale = newer.clone();
        stale.value = "stale".into();
        assert!(
            store
                .keep_newer_memory_node(&access, &stale, &older, "cube", None)
                .await
                .is_err()
        );
        assert!(
            store
                .read_memory(&session, "older")
                .await
                .unwrap()
                .is_some()
        );
        sqlx::query("CREATE TRIGGER reject_hard_audit BEFORE INSERT ON memos_event_logs BEGIN SELECT RAISE(ABORT,'audit unavailable'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .keep_newer_memory_node(&access, &newer, &older, "cube", None)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .read_memory(&session, "older")
                .await
                .unwrap()
                .unwrap()
                .metadata,
            older.metadata
        );
        let edges: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(edges, 1);
        let revision: i64 =
            sqlx::query_scalar("SELECT revision FROM memory_vector_jobs WHERE memory_id=?")
                .bind(&older.id)
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(revision, 1);
        sqlx::query("DROP TRIGGER reject_hard_audit")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .keep_newer_memory_node(&access, &newer, &older, "cube", None)
            .await
            .unwrap();
        assert!(
            store
                .read_memory(&session, "older")
                .await
                .unwrap()
                .is_none()
        );
        let retained = store.read_memory(&session, "newer").await.unwrap().unwrap();
        assert_eq!(retained.metadata, newer.metadata);
        assert_eq!(retained.updated_at, newer.updated_at);
        let edges: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(edges, 0);
        let revision: i64 =
            sqlx::query_scalar("SELECT revision FROM memory_vector_jobs WHERE memory_id=?")
                .bind(&older.id)
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(revision, 2);
        let logs = store
            .memory_events(&access, "root", "cube", 0, 100)
            .await
            .unwrap();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].1["memcube_log_content"][0]["operation"], "DELETE");
    }
    #[tokio::test]
    async fn fused_nodes_archive_sources_inherit_edges_and_roll_back_stale_snapshots() {
        use crate::{MemoryAccessContext, MemoryEntry, MemoryScope, MemoryStore};
        let dir = tempfile::tempdir().unwrap();
        let store = super::SqliteMemoryStore::new(dir.path().join("fusion.sqlite"))
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("fusion").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let make = |key: &str| {
            let mut entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("workspace", Some("root".into()), None);
            entry.metadata = serde_json::json!({"version":1,"status":"activated","mem_cube_id":"cube","memory_type":"LongTermMemory"});
            entry
        };
        let first = make("first");
        let second = make("second");
        let peer = make("peer");
        let fused = make("fused");
        for entry in [&first, &second, &peer] {
            store.save_memory(entry.clone()).await.unwrap();
        }
        store
            .add_memory_edge(&access, &first.id, &peer.id, "RELATED")
            .await
            .unwrap();
        store
            .add_memory_edge(&access, &peer.id, &second.id, "PARENT")
            .await
            .unwrap();
        store
            .add_memory_edge(&access, &first.id, &second.id, "RELATED")
            .await
            .unwrap();
        let historic = make("historic");
        store.save_memory(historic.clone()).await.unwrap();
        store
            .add_memory_edge(&access, &first.id, &historic.id, "RELATED")
            .await
            .unwrap();
        store
            .revise_memory_batch(
                &access,
                &[(
                    historic.id.clone(),
                    1,
                    Some(historic.value.clone()),
                    serde_json::json!({"status":"archived"}),
                )],
            )
            .await
            .unwrap();
        let mut stale = second.clone();
        stale.metadata["changed"] = true.into();
        assert!(
            store
                .merge_memory_nodes(&access, &fused, &[first.clone(), stale], "cube", None)
                .await
                .is_err()
        );
        assert!(
            store
                .read_memory(&session, "fused")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .read_memory(&session, "first")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .memory_events(&access, "root", "cube", 0, 100)
                .await
                .unwrap()
                .is_empty()
        );
        store
            .merge_memory_nodes(
                &access,
                &fused,
                &[first.clone(), second.clone()],
                "cube",
                None,
            )
            .await
            .unwrap();
        let exported = store.export_memories(&access).await.unwrap();
        for id in [&first.id, &second.id] {
            let source = exported
                .entries
                .iter()
                .find(|entry| &entry.id == id)
                .unwrap();
            assert_eq!(source.metadata["status"], "archived");
            assert_eq!(source.metadata["version"], 2);
        }
        let lineage: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM memory_edges WHERE target_id=? AND relation='MERGED_TO'",
        )
        .bind(&fused.id)
        .fetch_one(&store.pool)
        .await
        .unwrap();
        assert_eq!(lineage, 2);
        let neighbors = store
            .memory_neighbors(
                &access,
                &fused.id,
                "RELATED",
                crate::memory_graph::Direction::Outgoing,
            )
            .await
            .unwrap();
        assert_eq!(neighbors, vec![peer.id.clone()]);
        let parents = store
            .memory_neighbors(
                &access,
                &peer.id,
                "PARENT",
                crate::memory_graph::Direction::Outgoing,
            )
            .await
            .unwrap();
        assert_eq!(parents, vec![fused.id.clone()]);
        let loops: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges WHERE source_id=target_id")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(loops, 0);
        let historical:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges WHERE source_id=? AND target_id=? AND relation='RELATED'").bind(&fused.id).bind(&historic.id).fetch_one(&store.pool).await.unwrap();
        assert_eq!(historical, 1);
        let before = store
            .memory_events(&access, "root", "cube", 0, 100)
            .await
            .unwrap();
        assert_eq!(before[0].1["memory_len"], 3);
        assert!(
            store
                .merge_memory_nodes(&access, &make("retry"), &[first, second], "cube", None)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .memory_events(&access, "root", "cube", 0, 100)
                .await
                .unwrap(),
            before
        );
        let left = make("left");
        let right = make("right");
        let blocked = make("blocked");
        let failed = make("failed-fusion");
        for entry in [&left, &right, &blocked] {
            store.save_memory(entry.clone()).await.unwrap();
        }
        store
            .add_memory_edge(&access, &left.id, &blocked.id, "RELATED")
            .await
            .unwrap();
        store
            .tombstone_memory(&access, &session, "blocked", "removed")
            .await
            .unwrap();
        let logs_before = store
            .memory_events(&access, "root", "cube", 0, 100)
            .await
            .unwrap();
        assert!(
            store
                .merge_memory_nodes(
                    &access,
                    &failed,
                    &[left.clone(), right.clone()],
                    "cube",
                    None
                )
                .await
                .is_err()
        );
        assert!(
            store
                .read_memory(&session, "failed-fusion")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .read_memory(&session, "left")
                .await
                .unwrap()
                .unwrap()
                .metadata,
            left.metadata
        );
        assert_eq!(
            store
                .read_memory(&session, "right")
                .await
                .unwrap()
                .unwrap()
                .metadata,
            right.metadata
        );
        assert_eq!(
            store
                .memory_events(&access, "root", "cube", 0, 100)
                .await
                .unwrap(),
            logs_before
        );
        let jobs: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM memory_vector_jobs WHERE memory_id=?")
                .bind(&failed.id)
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(jobs, 0);
    }
    use super::*;

    #[tokio::test]
    async fn feedback_task_lookup_is_idempotent_and_acl_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("feedback-idempotency.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("feedback-session").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let owner = MemoryAccessContext::for_session(
            "workspace",
            &session,
            Some("owner".into()),
            Some("agent".into()),
        );
        let foreign = MemoryAccessContext::for_session(
            "workspace",
            &session,
            Some("other".into()),
            Some("agent".into()),
        );
        let mut entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "feedback:task-1".into(),
            "corrected preference".into(),
        )
        .with_ownership("workspace", Some("owner".into()), Some("agent".into()))
        .with_source("mem_feedback");
        entry.metadata["feedback_task_id"] = "task-1".into();
        store.save_memory(entry.clone()).await.unwrap();

        let found = store
            .find_feedback_task(&owner, "task-1")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(found.id, entry.id);
        assert!(
            store
                .find_feedback_task(&foreign, "task-1")
                .await
                .unwrap()
                .is_none()
        );
        assert!(store.find_feedback_task(&owner, " ").await.is_err());
        assert!(
            store
                .tombstone_memory(&owner, &session, "feedback:task-1", "test")
                .await
                .unwrap()
        );
        assert!(
            store
                .find_feedback_task(&owner, "task-1")
                .await
                .unwrap()
                .is_none()
        );
    }
    use tempfile::tempdir;

    #[tokio::test]
    async fn test_sqlite_thread_store() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");

        let store = SqliteThreadStore::new(&db_path).await.unwrap();

        // Create thread
        let thread = store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("/test"),
                model: Some("claude-sonnet-4-6".to_string()),
                name: Some("Test Thread".to_string()),
                parent_thread_id: None,
            })
            .await
            .unwrap();

        assert!(thread.name.is_some());

        // Read thread
        let read = store.read_thread(&thread.id).await.unwrap();
        assert!(read.is_some());

        // List threads
        let page = store
            .list_threads(ListThreadsParams::default())
            .await
            .unwrap();
        assert_eq!(page.threads.len(), 1);

        // Archive thread
        store.archive_thread(&thread.id).await.unwrap();
        let archived = store.read_thread(&thread.id).await.unwrap();
        assert_eq!(archived.unwrap().status, ThreadStatus::Archived);
    }

    #[tokio::test]
    async fn sqlite_reads_reject_corrupt_persisted_values_without_panicking() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("corrupt.db");
        let store = SqliteThreadStore::new(&db_path).await.unwrap();
        let thread = store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("/test"),
                model: None,
                name: None,
                parent_thread_id: None,
            })
            .await
            .unwrap();

        sqlx::query("UPDATE threads SET status = 'corrupt', message_count = -1 WHERE id = ?")
            .bind(thread.id.as_str())
            .execute(store.pool())
            .await
            .unwrap();
        assert!(matches!(
            store.read_thread(&thread.id).await,
            Err(DatabaseError::InvalidInput(reason)) if reason.contains("threads.status")
        ));

        sqlx::query("UPDATE threads SET status = 'active', message_count = 0 WHERE id = ?")
            .bind(thread.id.as_str())
            .execute(store.pool())
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO session_events (thread_id, kind, content, timestamp) VALUES (?, 'message', '{broken', 1)",
        )
        .bind(thread.id.as_str())
        .execute(store.pool())
        .await
        .unwrap();
        assert!(matches!(
            store
                .read_events(&thread.id, ListEventsParams::default())
                .await,
            Err(DatabaseError::InvalidInput(reason)) if reason.contains("session_events.content")
        ));
    }

    #[tokio::test]
    async fn test_sqlite_goal_store() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");

        let store = SqliteGoalStore::new(&db_path).await.unwrap();
        let thread_store = SqliteThreadStore::from_pool(store.pool.clone());
        let thread_id = thread_store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("/test"),
                model: None,
                name: None,
                parent_thread_id: None,
            })
            .await
            .unwrap()
            .id;

        // Create goal
        let goal = store
            .create_goal(CreateGoalParams {
                thread_id: thread_id.clone(),
                description: "Test goal".to_string(),
                parent_goal_id: None,
            })
            .await
            .unwrap();

        assert_eq!(goal.status, GoalStatus::Pending);

        // Update goal
        store
            .update_goal(
                &goal.id,
                GoalPatch {
                    status: Some(GoalStatus::InProgress),
                    progress: Some(0.5),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        let updated = store.read_goal(&goal.id).await.unwrap();
        assert_eq!(updated.unwrap().status, GoalStatus::InProgress);
    }

    #[tokio::test]
    async fn test_sqlite_memory_store() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");

        let store = SqliteMemoryStore::new(&db_path).await.unwrap();
        let thread_store = SqliteThreadStore::from_pool(store.pool.clone());
        let thread_id = thread_store
            .create_thread(CreateThreadParams {
                working_dir: PathBuf::from("/test"),
                model: None,
                name: None,
                parent_thread_id: None,
            })
            .await
            .unwrap()
            .id;

        // Save memory
        let memory = MemoryEntry::new(
            thread_id.clone(),
            MemoryScope::Project,
            "test_key".to_string(),
            "test_value".to_string(),
        );

        store.save_memory(memory).await.unwrap();

        // Read memory
        let read = store.read_memory(&thread_id, "test_key").await.unwrap();
        assert!(read.is_some());
        assert_eq!(read.unwrap().value, "test_value");

        // List memories
        let list = store.list_memories(&thread_id).await.unwrap();
        assert_eq!(list.len(), 1);

        let item = &list[0];
        let access = MemoryAccessContext::for_session("", &thread_id, None, None);
        assert!(
            store
                .update_memory_embedding(
                    &access,
                    &item.id,
                    "test_value",
                    "embed",
                    "pipeline-v1",
                    &[1., 0.]
                )
                .await
                .unwrap()
        );
        let updated = store
            .read_memory(&thread_id, "test_key")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.metadata["embedding"], serde_json::json!([1., 0.]));
        assert_eq!(updated.metadata["version"], 1);
        assert_eq!(updated.embedding_model.as_deref(), Some("embed"));
        assert!(
            !store
                .update_memory_embedding(
                    &access,
                    &item.id,
                    "stale source",
                    "embed",
                    "pipeline-v1",
                    &[0., 1.]
                )
                .await
                .unwrap()
        );
        // Delete memory
        store.delete_memory(&thread_id, "test_key").await.unwrap();
        let deleted = store.read_memory(&thread_id, "test_key").await.unwrap();
        assert!(deleted.is_none());
        assert!(
            !store
                .update_memory_embedding(
                    &access,
                    &item.id,
                    "test_value",
                    "embed",
                    "pipeline-v1",
                    &[1., 0.]
                )
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn sqlite_stores_reject_orphan_goal_memory_and_events() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let thread_store = SqliteThreadStore::new(&db_path).await.unwrap();
        let goal_store = SqliteGoalStore::from_pool(thread_store.pool().clone());
        let memory_store = SqliteMemoryStore::from_pool(thread_store.pool().clone());
        let missing = SessionId::new("missing-thread").unwrap();

        assert!(
            goal_store
                .create_goal(CreateGoalParams {
                    thread_id: missing.clone(),
                    description: "orphan".to_string(),
                    parent_goal_id: None,
                })
                .await
                .is_err()
        );
        assert!(
            memory_store
                .save_memory(MemoryEntry::new(
                    missing.clone(),
                    MemoryScope::Project,
                    "orphan".to_string(),
                    "value".to_string(),
                ))
                .await
                .is_err()
        );
        assert!(
            thread_store
                .append_events(
                    &missing,
                    &[SessionEvent::new(
                        missing.clone(),
                        EventKind::Message,
                        serde_json::json!({"text":"orphan"}),
                    )],
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn memory_revision_batch_rolls_back_conflicts() {
        let dir = tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("revision.db"))
            .await
            .unwrap();
        let session = SessionId::new("revision-session").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        let entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "key".into(),
            "original".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None);
        let id = entry.id.clone();
        store.save_memory(entry).await.unwrap();
        let patch = serde_json::json!({"preference":"tea","embedding":[1.0,0.5],"embedding_model":"embed","embedding_version":"v1"});
        let inserted = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "new-preference".into(),
            "tea".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None);
        let inserted_id = inserted.id.clone();
        assert!(
            store
                .mutate_memory_batch(
                    &access,
                    &[inserted.clone()],
                    &[("missing".into(), 1, None, patch.clone())],
                    None
                )
                .await
                .is_err()
        );
        assert!(
            store
                .vector_job_memory(&access, &inserted_id)
                .await
                .unwrap()
                .is_none()
        );
        store
            .mutate_memory_batch(&access, &[inserted.clone()], &[], None)
            .await
            .unwrap();
        assert_eq!(
            store
                .vector_job_memory(&access, &inserted_id)
                .await
                .unwrap()
                .unwrap()
                .value,
            "tea"
        );
        assert!(
            store
                .mutate_memory_batch(&access, &[inserted], &[], None)
                .await
                .is_err()
        );
        assert!(
            store
                .revise_memory_batch(
                    &access,
                    &[
                        (id.clone(), 1, Some("changed".into()), patch.clone()),
                        ("missing".into(), 1, None, patch.clone())
                    ]
                )
                .await
                .is_err()
        );
        let outsider =
            MemoryAccessContext::for_session("workspace", &session, Some("stranger".into()), None);
        let outsider_result = store
            .revise_memory_batch_with_snapshots(
                &outsider,
                &[(id.clone(), 1, Some("unauthorized".into()), patch.clone())],
                Some(&[store
                    .vector_job_memory(&access, &id)
                    .await
                    .unwrap()
                    .unwrap()]),
            )
            .await;
        assert!(
            outsider_result.is_err(),
            "ACL must reject before snapshot comparison"
        );
        assert_eq!(
            store
                .vector_job_memory(&access, &id)
                .await
                .unwrap()
                .unwrap()
                .value,
            "original"
        );
        store
            .revise_memory_batch(
                &access,
                &[(id.clone(), 1, Some("changed".into()), patch.clone())],
            )
            .await
            .unwrap();
        let updated = store
            .vector_job_memory(&access, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated.value, "changed");
        assert_eq!(updated.metadata["version"], 2);
        assert_eq!(updated.embedding_model.as_deref(), Some("embed"));
        assert_eq!(updated.embedding_version.as_deref(), Some("v1"));
        assert_eq!(updated.embedding_dimension, Some(2));
        assert!(store.revise_memory_batch(&access,&[(id.clone(),2,Some("bad".into()),serde_json::json!({"embedding":[],"embedding_model":"embed","embedding_version":"v1"}))]).await.is_err());
        sqlx::query("UPDATE memories SET value='concurrent' WHERE id=?")
            .bind(&id)
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .revise_memory_batch_with_snapshots(
                    &access,
                    &[(id.clone(), 2, Some("overwrite".into()), patch.clone())],
                    Some(&[updated])
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .vector_job_memory(&access, &id)
                .await
                .unwrap()
                .unwrap()
                .value,
            "concurrent"
        );
        assert!(
            store
                .revise_memory_batch(&access, &[(id.clone(), 1, None, patch.clone())])
                .await
                .is_err()
        );
        assert!(
            store
                .revise_memory_batch(
                    &MemoryAccessContext::for_session(
                        "workspace",
                        &session,
                        Some("stranger".into()),
                        None
                    ),
                    &[(id, 2, None, patch)]
                )
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn concurrent_feedback_revisions_allow_only_one_snapshot_winner() {
        let dir = tempdir().unwrap();
        let store = std::sync::Arc::new(
            SqliteMemoryStore::new(dir.path().join("feedback-race.db"))
                .await
                .unwrap(),
        );
        let session = SessionId::new("feedback-race").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        let mut entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "favorite".into(),
            "likes tea".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None);
        entry.metadata["version"] = serde_json::json!(1);
        let id = entry.id.clone();
        store.save_memory(entry).await.unwrap();
        let snapshot = store
            .vector_job_memory(&access, &id)
            .await
            .unwrap()
            .unwrap();
        let left = store.clone();
        let right = store.clone();
        let left_access = access.clone();
        let right_access = access.clone();
        let left_snapshot = snapshot.clone();
        let right_snapshot = snapshot.clone();
        let left_id = id.clone();
        let right_id = id.clone();
        let left_write = async move {
            left.revise_memory_batch_with_snapshots(
                &left_access,
                &[(
                    left_id,
                    1,
                    Some("likes coffee".into()),
                    serde_json::json!({"feedback_time":null}),
                )],
                Some(&[left_snapshot]),
            )
            .await
        };
        let right_write = async move {
            right
                .revise_memory_batch_with_snapshots(
                    &right_access,
                    &[(
                        right_id,
                        1,
                        Some("likes water".into()),
                        serde_json::json!({"feedback_time":null}),
                    )],
                    Some(&[right_snapshot]),
                )
                .await
        };
        let (left_result, right_result) = tokio::join!(left_write, right_write);
        assert_ne!(
            left_result.is_ok(),
            right_result.is_ok(),
            "exactly one stale-snapshot writer must win"
        );
        let committed = store
            .vector_job_memory(&access, &snapshot.id)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            committed.value.as_str(),
            "likes coffee" | "likes water"
        ));
        assert_eq!(committed.metadata["version"], 2);
        assert!(committed.metadata["feedback_time"].is_null());
        let encoded = serde_json::to_string(&committed.metadata).unwrap();
        let decoded: serde_json::Value = serde_json::from_str(&encoded).unwrap();
        assert!(decoded["feedback_time"].is_null());
    }

    #[tokio::test]
    async fn archive_revision_preserves_unchanged_embedding_descriptor() {
        let dir = tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("archive.db"))
            .await
            .unwrap();
        let session = SessionId::new("archive-session").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        let mut entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "key".into(),
            "original".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None)
        .with_embedding("embed", "v1", 2, false);
        entry.metadata = serde_json::json!({"version":1,"embedding":[1.0,0.0],"embedding_model":"embed","embedding_version":"v1"});
        let id = entry.id.clone();
        store.save_memory(entry).await.unwrap();
        store
            .revise_memory_batch(
                &access,
                &[(
                    id.clone(),
                    1,
                    Some("original".into()),
                    serde_json::json!({"status":"archived"}),
                )],
            )
            .await
            .unwrap();
        let archived = store
            .vector_job_memory(&access, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(archived.metadata["status"], "archived");
        assert_eq!(archived.embedding_model.as_deref(), Some("embed"));
        assert_eq!(archived.embedding_version.as_deref(), Some("v1"));
        assert_eq!(archived.embedding_dimension, Some(2));
        assert!(
            store
                .revise_memory_batch(
                    &access,
                    &[(
                        id.clone(),
                        2,
                        Some("original".into()),
                        serde_json::json!({"status":"invalid"})
                    )]
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .vector_job_memory(&access, &id)
                .await
                .unwrap()
                .unwrap()
                .metadata["version"],
            2
        );
    }
    #[test]
    fn import_checks_each_record_owner_not_only_bundle_workspace() {
        let session = SessionId::new("import-owner-check").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace-a", &session, Some("user-a".into()), None);
        let entry = MemoryEntry::new(
            session,
            MemoryScope::Project,
            "secret".into(),
            "foreign record".into(),
        )
        .with_ownership("workspace-a", Some("user-b".into()), None);
        let bundle = MemoryExportBundle {
            schema_version: MemoryExportBundle::SCHEMA_VERSION,
            source_workspace_id: "workspace-a".into(),
            exported_at: 0,
            entries: vec![entry],
        };
        assert!(
            validate_memory_import(&access, bundle, MemoryImportPolicy::SameWorkspaceOnly).is_err()
        );
    }
    #[tokio::test]
    async fn memory_acl_ttl_tombstone_embedding_and_cross_workspace_import_are_enforced() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("memory-v2.db");
        let store = SqliteMemoryStore::new(&db_path).await.unwrap();
        let session = SessionId::new("memory-v2-session").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();

        let owner = MemoryAccessContext::for_session(
            "workspace-a",
            &session,
            Some("user-a".to_string()),
            Some("agent-a".to_string()),
        );
        let foreign_user = MemoryAccessContext::for_session(
            "workspace-a",
            &session,
            Some("user-b".to_string()),
            Some("agent-a".to_string()),
        );
        let entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "build-warning".to_string(),
            "use the pinned compiler".to_string(),
        )
        .with_ownership(
            "workspace-a",
            Some("user-a".to_string()),
            Some("agent-a".to_string()),
        )
        .with_source("conversation")
        .with_embedding("embed-v3", "2026-08", 1536, true);
        store.save_memory(entry).await.unwrap();

        let visible = store
            .read_memory_authorized(&owner, &session, "build-warning")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(visible.embedding_version.as_deref(), Some("2026-08"));
        assert_eq!(visible.embedding_dimension, Some(1536));
        assert!(visible.accessed_at.is_some());
        assert!(
            store
                .read_memory_authorized(&foreign_user, &session, "build-warning")
                .await
                .unwrap()
                .is_none()
        );

        let bundle = store.export_memories(&owner).await.unwrap();
        let workspace_b = MemoryAccessContext::for_session(
            "workspace-b",
            &session,
            Some("user-a".to_string()),
            Some("agent-a".to_string()),
        );
        assert!(
            store
                .import_memories(
                    &workspace_b,
                    bundle.clone(),
                    MemoryImportPolicy::SameWorkspaceOnly,
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .import_memories(
                    &workspace_b,
                    bundle,
                    MemoryImportPolicy::RemapToCurrentWorkspace,
                )
                .await
                .unwrap(),
            1
        );
        assert!(
            store
                .tombstone_memory(&workspace_b, &session, "build-warning", "superseded")
                .await
                .unwrap()
        );
        assert!(
            store
                .read_memory_authorized(&workspace_b, &session, "build-warning")
                .await
                .unwrap()
                .is_none()
        );
        let tombstone_bundle = store.export_memories(&workspace_b).await.unwrap();
        assert_eq!(tombstone_bundle.entries.len(), 1);
        assert_eq!(
            tombstone_bundle.entries[0].deletion_reason.as_deref(),
            Some("superseded")
        );
        assert_eq!(
            store
                .import_memories(
                    &owner,
                    tombstone_bundle,
                    MemoryImportPolicy::RemapToCurrentWorkspace,
                )
                .await
                .unwrap(),
            1
        );
        let propagated = store.export_memories(&owner).await.unwrap();
        assert_eq!(propagated.entries.len(), 1);
        assert!(propagated.entries[0].deleted_at.is_some());

        let expired = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "expired".to_string(),
            "old".to_string(),
        )
        .with_ownership("workspace-a", Some("user-a".to_string()), None)
        .with_expiration(chrono::Utc::now().timestamp() - 1);
        store.save_memory(expired).await.unwrap();
        assert!(
            store
                .read_memory_authorized(&owner, &session, "expired")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(store.clear_expired().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn authorized_reads_and_tombstones_select_only_the_matching_owner_record() {
        let dir = tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("same-key-owners.db"))
            .await
            .unwrap();
        let session = SessionId::new("same-key-session").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let alice =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        let bob = MemoryAccessContext::for_session("workspace", &session, Some("bob".into()), None);
        for (owner, value) in [("alice", "Alice value"), ("bob", "Bob value")] {
            let entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                "shared-key".into(),
                value.into(),
            )
            .with_ownership("workspace", Some(owner.into()), None);
            store.save_memory(entry).await.unwrap();
        }
        assert_eq!(
            store
                .read_memory_authorized(&alice, &session, "shared-key")
                .await
                .unwrap()
                .unwrap()
                .value,
            "Alice value"
        );
        assert!(
            store
                .tombstone_memory(&alice, &session, "shared-key", "user requested")
                .await
                .unwrap()
        );
        assert!(
            store
                .read_memory_authorized(&alice, &session, "shared-key")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .read_memory_authorized(&bob, &session, "shared-key")
                .await
                .unwrap()
                .unwrap()
                .value,
            "Bob value"
        );
        let session_memory = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "session-only-key".into(),
            "session value".into(),
        )
        .with_ownership("workspace", Some("alice".into()), None);
        store.save_memory(session_memory).await.unwrap();
        let other_session = SessionId::new("other-session").unwrap();
        let mut same_user_other_session = MemoryAccessContext::for_session(
            "workspace",
            &other_session,
            Some("alice".into()),
            None,
        );
        assert!(
            store
                .read_memory_authorized(&same_user_other_session, &session, "session-only-key")
                .await
                .unwrap()
                .is_none()
        );
        same_user_other_session.allow_cross_session = true;
        assert!(
            store
                .read_memory_authorized(&same_user_other_session, &session, "session-only-key")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .read_memory_authorized_any_session(&same_user_other_session, "session-only-key")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .list_memories_authorized(&same_user_other_session)
                .await
                .unwrap()
                .iter()
                .any(|entry| entry.key == "session-only-key")
        );
    }

    #[tokio::test]
    async fn exact_memory_deletion_preserves_same_key_scopes_and_checks_owner() {
        let dir = tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("exact-memory-delete.db"))
            .await
            .unwrap();
        let session = SessionId::new("exact-delete-session").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let alice =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        let session_entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Session,
            "same-key".into(),
            "session value".into(),
        )
        .with_ownership("workspace", Some("alice".into()), None);
        let workspace_entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Workspace,
            "same-key".into(),
            "workspace value".into(),
        )
        .with_ownership("workspace", Some("alice".into()), None);
        let foreign = MemoryEntry::new(
            session.clone(),
            MemoryScope::Workspace,
            "same-key".into(),
            "foreign value".into(),
        )
        .with_ownership("workspace", Some("bob".into()), None);
        let workspace_id = workspace_entry.id.clone();
        let foreign_id = foreign.id.clone();
        for entry in [session_entry, workspace_entry, foreign] {
            store.save_memory(entry).await.unwrap();
        }
        assert!(
            !store
                .tombstone_memory_entry(&alice, &foreign_id, "unauthorized")
                .await
                .unwrap()
        );
        assert!(
            store
                .tombstone_memory_entry(&alice, &workspace_id, "selected row")
                .await
                .unwrap()
        );
        let visible = store.list_memories_authorized(&alice).await.unwrap();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].value, "session value");
        let bundle = store.export_memories(&alice).await.unwrap();
        let tombstone = bundle
            .entries
            .iter()
            .find(|entry| entry.id == workspace_id)
            .unwrap();
        assert!(tombstone.deleted_at.is_some());
        assert_eq!(tombstone.deletion_reason.as_deref(), Some("selected row"));
        let bob = MemoryAccessContext::for_session("workspace", &session, Some("bob".into()), None);
        assert_eq!(
            store.list_memories_authorized(&bob).await.unwrap()[0].value,
            "foreign value"
        );
    }

    #[tokio::test]
    async fn memory_schema_v1_is_migrated_without_losing_records() {
        let dir = tempdir().unwrap();
        let db_path = dir.path().join("memory-v1.db");
        let url = format!("sqlite:{}?mode=rwc", db_path.display());
        let pool = SqlitePool::connect(&url).await.unwrap();
        sqlx::raw_sql(
            "CREATE TABLE threads (id TEXT PRIMARY KEY NOT NULL, name TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL, working_dir TEXT NOT NULL, model TEXT, status TEXT NOT NULL DEFAULT 'active', message_count INTEGER NOT NULL DEFAULT 0, goal_id TEXT, parent_thread_id TEXT, metadata_json TEXT); CREATE TABLE memories (id TEXT PRIMARY KEY NOT NULL, thread_id TEXT NOT NULL, scope TEXT NOT NULL DEFAULT 'project', key TEXT NOT NULL, value TEXT NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER); INSERT INTO threads (id, created_at, updated_at, working_dir, status, message_count) VALUES ('legacy-session', 10, 10, '/legacy', 'active', 0); INSERT INTO memories (id, thread_id, scope, key, value, created_at) VALUES ('legacy-memory', 'legacy-session', 'project', 'legacy-key', 'legacy-value', 10);",
        )
        .execute(&pool)
        .await
        .unwrap();
        pool.close().await;

        let store = SqliteMemoryStore::new(&db_path).await.unwrap();
        let session = SessionId::new("legacy-session").unwrap();
        let migrated = store
            .read_memory(&session, "legacy-key")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(migrated.value, "legacy-value");
        assert_eq!(migrated.updated_at, 10);
        assert_eq!(migrated.source, "conversation");
        assert!(migrated.workspace_id.is_empty());
    }
}
