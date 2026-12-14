//! Native durable implementation of MemOS TaskStatusTracker semantics.
//! SQLite replaces Redis; explicit access context protects user and workspace boundaries.
use crate::{DatabaseError, DatabaseResult, MemoryAccessContext, sqlite_async::SqliteMemoryStore};
use serde_json::{Value, json};
use sqlx::SqlitePool;

pub(crate) async fn initialize(pool: &SqlitePool) -> DatabaseResult<()> {
    sqlx::raw_sql("CREATE TABLE IF NOT EXISTS memos_task_status (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,task_id TEXT NOT NULL,payload TEXT NOT NULL,
      PRIMARY KEY(workspace,user_id,task_id));
      CREATE TABLE IF NOT EXISTS memos_optimizer_clock (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,last_enqueued INTEGER NOT NULL,
      PRIMARY KEY(workspace,user_id,cube_id));
      CREATE TABLE IF NOT EXISTS memos_optimizer_preparations (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,payload TEXT NOT NULL,dirty INTEGER NOT NULL DEFAULT 0,
      PRIMARY KEY(workspace,user_id,cube_id));
      CREATE TABLE IF NOT EXISTS memos_dream_signals (
      sequence INTEGER PRIMARY KEY AUTOINCREMENT,workspace TEXT NOT NULL,user_id TEXT NOT NULL,
      cube_id TEXT NOT NULL,memory_id TEXT NOT NULL,
      UNIQUE(workspace,user_id,cube_id,memory_id));
      CREATE TABLE IF NOT EXISTS memos_dream_runs (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,
      PRIMARY KEY(workspace,user_id,cube_id));
      CREATE TABLE IF NOT EXISTS memos_dream_leases (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,lease_until INTEGER NOT NULL,access_json TEXT NOT NULL,
      PRIMARY KEY(workspace,user_id,cube_id));
      CREATE TABLE IF NOT EXISTS memos_dream_retries (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,attempts INTEGER NOT NULL,next_attempt_at INTEGER NOT NULL,
      PRIMARY KEY(workspace,user_id,cube_id));
      CREATE TABLE IF NOT EXISTS memos_skill_publications (
      publication_id TEXT PRIMARY KEY,workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,memory_id TEXT NOT NULL,
      backend TEXT NOT NULL,locator TEXT NOT NULL,state TEXT NOT NULL,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,
      UNIQUE(workspace,user_id,cube_id,memory_id,locator));
      CREATE INDEX IF NOT EXISTS idx_memos_skill_publication_memory ON memos_skill_publications(workspace,user_id,cube_id,memory_id);
      CREATE INDEX IF NOT EXISTS idx_memos_skill_publication_recovery ON memos_skill_publications(state,updated_at);
      CREATE TABLE IF NOT EXISTS memos_dream_receipts (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,
      through_sequence INTEGER NOT NULL,output_ids TEXT NOT NULL,
      PRIMARY KEY(workspace,user_id,cube_id,task_id));
      CREATE TABLE IF NOT EXISTS memos_dream_plans (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,payload TEXT NOT NULL,
      PRIMARY KEY(workspace,user_id,cube_id,task_id));
      CREATE TABLE IF NOT EXISTS memos_dream_hook_outbox (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,task_id TEXT NOT NULL,payload TEXT NOT NULL,
      lease_token TEXT,lease_until INTEGER NOT NULL DEFAULT 0,attempts INTEGER NOT NULL DEFAULT 0,last_error TEXT,
      PRIMARY KEY(workspace,user_id,cube_id,task_id));
      CREATE TABLE IF NOT EXISTS memos_task_user_expiry (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,expires_at INTEGER NOT NULL,
      PRIMARY KEY(workspace,user_id));
      CREATE TABLE IF NOT EXISTS memos_pending_tasks (
      sequence INTEGER PRIMARY KEY AUTOINCREMENT,workspace TEXT NOT NULL,user_id TEXT NOT NULL,
      cube_id TEXT NOT NULL,task_id TEXT NOT NULL,payload TEXT NOT NULL,
      lease_token TEXT,lease_until INTEGER NOT NULL DEFAULT 0,
      UNIQUE(workspace,user_id,task_id));
      CREATE INDEX IF NOT EXISTS idx_memos_pending_scope ON memos_pending_tasks(workspace,user_id,cube_id,sequence);
      CREATE TABLE IF NOT EXISTS memos_task_log_receipts (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,task_id TEXT NOT NULL,payload TEXT NOT NULL,
      PRIMARY KEY(workspace,user_id,task_id));
      CREATE TABLE IF NOT EXISTS memos_business_items (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,business_id TEXT NOT NULL,task_id TEXT NOT NULL,expires_at INTEGER NOT NULL,
      PRIMARY KEY(workspace,user_id,business_id,task_id));
      CREATE TABLE IF NOT EXISTS memos_event_logs (
      sequence INTEGER PRIMARY KEY AUTOINCREMENT,workspace TEXT NOT NULL,user_id TEXT NOT NULL,
      cube_id TEXT NOT NULL,event_id TEXT NOT NULL,payload TEXT NOT NULL,UNIQUE(workspace,user_id,event_id));
      CREATE INDEX IF NOT EXISTS idx_memos_events_owner ON memos_event_logs(workspace,user_id,cube_id,sequence);
      CREATE TABLE IF NOT EXISTS memos_query_monitor (
      sequence INTEGER PRIMARY KEY AUTOINCREMENT,workspace TEXT NOT NULL,user_id TEXT NOT NULL,
      cube_id TEXT NOT NULL,item_id TEXT NOT NULL,payload TEXT NOT NULL,
      UNIQUE(workspace,user_id,cube_id,item_id));
      CREATE INDEX IF NOT EXISTS idx_memos_query_monitor_scope ON memos_query_monitor(workspace,user_id,cube_id,sequence);
      CREATE TABLE IF NOT EXISTS memos_working_monitor (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,
      version INTEGER NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(workspace,user_id,cube_id));
      CREATE TABLE IF NOT EXISTS memos_activation_monitor (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,
      version INTEGER NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(workspace,user_id,cube_id));
      CREATE TABLE IF NOT EXISTS memos_activation_cache (
      workspace TEXT NOT NULL,user_id TEXT NOT NULL,cube_id TEXT NOT NULL,
      version INTEGER NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(workspace,user_id,cube_id));")
        .execute(pool).await.map_err(DatabaseError::Sqlite)?;
    Ok(())
}
fn authorize(access: &MemoryAccessContext, user: &str) -> DatabaseResult<()> {
    if user.is_empty() || (!access.system && access.user_id.as_deref() != Some(user)) {
        return Err(DatabaseError::InvalidInput(
            "task status user unavailable to requester".into(),
        ));
    }
    Ok(())
}
fn timestamp(now: i64) -> DatabaseResult<String> {
    chrono::DateTime::from_timestamp(now, 0)
        .map(|time| time.to_rfc3339())
        .ok_or_else(|| DatabaseError::InvalidInput("invalid task timestamp".into()))
}

fn retry_backoff_delay(base_delay: i64, retry_count: u64) -> i64 {
    let shift = retry_count.min(20) as u32;
    base_delay.saturating_mul(1_i64 << shift).min(86_400)
}

/// Legal task-status transitions. `completed` and `cancelled` are terminal:
/// a late worker result may re-assert them but can never reopen or replace
/// them, so a completion cannot overwrite an earlier cancellation.
/// A missing `from` means the task has no status row yet.
pub(crate) fn is_valid_task_transition(from: Option<&str>, to: &str) -> bool {
    match (from, to) {
        (None, _) => true,
        (Some(from), to) if from == to => true,
        (Some("waiting"), "in_progress" | "completed" | "failed" | "cancelled") => true,
        (Some("in_progress"), "waiting" | "completed" | "failed" | "cancelled") => true,
        (Some("failed"), "waiting" | "in_progress" | "completed" | "cancelled") => true,
        // 调度器重试同一条消息会用同一个 item id 重新提交,已完成的任务回到 waiting 是允许的;
        // cancelled 仍是终态;completed 也不能直接跳到 in_progress/failed。
        (Some("completed"), "waiting") => true,
        _ => false,
    }
}
impl SqliteMemoryStore {
    /// All replacements share the write lock used by output commits.
    pub async fn claim_dream_run(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
    ) -> DatabaseResult<Option<Vec<(i64, String)>>> {
        self.claim_dream_run_replacing(access, user, cube, task, None)
            .await
    }
    pub async fn current_dream_run(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
    ) -> DatabaseResult<Option<String>> {
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        sqlx::query_scalar(
            "SELECT task_id FROM memos_dream_runs WHERE workspace=? AND user_id=? AND cube_id=?",
        )
        .bind(&access.workspace_id)
        .bind(user)
        .bind(cube)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DatabaseError::Sqlite)
    }
    /// Compare-and-swap recovery fences the old worker before returning a fresh
    /// signal snapshot. A stale recovery request never replaces a newer owner.
    pub async fn claim_dream_run_replacing(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        expected: Option<&str>,
    ) -> DatabaseResult<Option<Vec<(i64, String)>>> {
        self.claim_dream_run_guarded(access, user, cube, task, expected, None)
            .await
    }
    pub async fn claim_expired_dream_run(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        expected: &str,
        now: i64,
    ) -> DatabaseResult<Option<Vec<(i64, String)>>> {
        self.claim_dream_run_guarded(access, user, cube, task, Some(expected), Some(now))
            .await
    }
    async fn claim_dream_run_guarded(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        expected: Option<&str>,
        expired_before: Option<i64>,
    ) -> DatabaseResult<Option<Vec<(i64, String)>>> {
        if task.trim().is_empty() || task.len() > 4096 {
            return Err(DatabaseError::InvalidInput("invalid Dream task".into()));
        }
        if expected.is_some_and(|old| old.trim().is_empty() || old.len() > 4096 || old == task) {
            return Err(DatabaseError::InvalidInput(
                "invalid Dream recovery task".into(),
            ));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let changed = if let Some(expected) = expected {
            sqlx::query("UPDATE memos_dream_runs SET task_id=? WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND (? IS NULL OR (NOT EXISTS(SELECT 1 FROM memos_dream_leases l WHERE l.workspace=memos_dream_runs.workspace AND l.user_id=memos_dream_runs.user_id AND l.cube_id=memos_dream_runs.cube_id AND l.task_id=memos_dream_runs.task_id AND l.lease_until>?) AND NOT EXISTS(SELECT 1 FROM memos_dream_retries q WHERE q.workspace=memos_dream_runs.workspace AND q.user_id=memos_dream_runs.user_id AND q.cube_id=memos_dream_runs.cube_id AND q.task_id=memos_dream_runs.task_id AND (q.next_attempt_at>? OR q.attempts>=5))))")
                .bind(task).bind(&access.workspace_id).bind(user).bind(cube).bind(expected)
                .bind(expired_before).bind(expired_before).bind(expired_before)
                .execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        } else {
            sqlx::query("INSERT INTO memos_dream_runs(workspace,user_id,cube_id,task_id) VALUES(?,?,?,?) ON CONFLICT DO NOTHING")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        };
        if changed == 0 {
            return Ok(None);
        }
        if expired_before.is_some() {
            sqlx::query("UPDATE memos_dream_retries SET task_id=? WHERE workspace=? AND user_id=? AND cube_id=?")
                .bind(task).bind(&access.workspace_id).bind(user).bind(cube).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        } else {
            sqlx::query(
                "DELETE FROM memos_dream_retries WHERE workspace=? AND user_id=? AND cube_id=?",
            )
            .bind(&access.workspace_id)
            .bind(user)
            .bind(cube)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
        }
        let now = chrono::Utc::now().timestamp();
        let access_json = serde_json::to_string(access)
            .map_err(|e| DatabaseError::InvalidInput(e.to_string()))?;
        sqlx::query("INSERT INTO memos_dream_leases(workspace,user_id,cube_id,task_id,lease_until,access_json) VALUES(?,?,?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO UPDATE SET task_id=excluded.task_id,lease_until=excluded.lease_until,access_json=excluded.access_json")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(now.saturating_add(120)).bind(access_json).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if let Some(old) = expected {
            sqlx::query("UPDATE memos_dream_plans SET task_id=? WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(task).bind(&access.workspace_id).bind(user).bind(cube).bind(old).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            Self::change_task_status_in_transaction(&mut tx, access, user, old,
                json!({"status":"cancelled","task_type":"mem_dream","mem_cube_id":cube,"cancelled_at":timestamp(now)?,"superseded_by":task}), false, false, now).await?;
        }
        Self::change_task_status_in_transaction(&mut tx, access, user, task,
            json!({"status":"waiting","task_type":"mem_dream","mem_cube_id":cube,"submitted_at":timestamp(now)?}), true, false, now).await?;
        let snapshot = sqlx::query_as("SELECT sequence,memory_id FROM memos_dream_signals WHERE workspace=? AND user_id=? AND cube_id=? ORDER BY sequence LIMIT 10000")
            .bind(&access.workspace_id).bind(user).bind(cube).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(Some(snapshot))
    }
    pub async fn start_dream_run(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
    ) -> DatabaseResult<bool> {
        self.update_owned_dream_run(access, user, cube, task, None)
            .await
    }
    pub async fn fail_dream_run(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        error: &str,
    ) -> DatabaseResult<bool> {
        self.update_owned_dream_run(access, user, cube, task, Some(error))
            .await
    }
    async fn update_owned_dream_run(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        error: Option<&str>,
    ) -> DatabaseResult<bool> {
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let owned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_dream_runs WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if owned == 0 {
            return Ok(false);
        }
        let now = chrono::Utc::now().timestamp();
        if error.is_none()
            && !Self::dream_run_is_live(&mut tx, access, user, cube, task, now).await?
        {
            return Ok(false);
        }
        let patch = match error {
            Some(error) => json!({"status":"failed","error":error,"failed_at":timestamp(now)?}),
            None => json!({"status":"in_progress","started_at":timestamp(now)?}),
        };
        Self::change_task_status_in_transaction(
            &mut tx, access, user, task, patch, false, false, now,
        )
        .await?;
        if error.is_some() {
            sqlx::query("DELETE FROM memos_dream_retries WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memos_dream_leases WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memos_dream_plans WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memos_dream_runs WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }
    /// Only the current task may release ownership and acknowledge its signal
    /// snapshot. A late/foreign completion cannot affect a replacement run.
    pub async fn finish_dream_run(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        through: Option<i64>,
    ) -> DatabaseResult<bool> {
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let changed = sqlx::query("DELETE FROM memos_dream_runs WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected();
        if changed == 0 {
            return Ok(false);
        }
        sqlx::query("DELETE FROM memos_dream_leases WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if let Some(through) = through {
            sqlx::query("DELETE FROM memos_dream_signals WHERE workspace=? AND user_id=? AND cube_id=? AND sequence<=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(through).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }
    pub async fn record_dream_signal(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        memory: &str,
    ) -> DatabaseResult<()> {
        if memory.trim().is_empty() || memory.len() > 4096 {
            return Err(DatabaseError::InvalidInput(
                "invalid Dream memory ID".into(),
            ));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        sqlx::query("INSERT INTO memos_dream_signals(workspace,user_id,cube_id,memory_id) VALUES(?,?,?,?) ON CONFLICT(workspace,user_id,cube_id,memory_id) DO UPDATE SET sequence=excluded.sequence")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(memory).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }
    pub async fn dream_signal_snapshot(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
    ) -> DatabaseResult<Vec<(i64, String)>> {
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        sqlx::query_as("SELECT sequence,memory_id FROM memos_dream_signals WHERE workspace=? AND user_id=? AND cube_id=? ORDER BY sequence LIMIT 10000")
            .bind(&access.workspace_id).bind(user).bind(cube).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)
    }
    pub async fn acknowledge_dream_signals(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        through: i64,
    ) -> DatabaseResult<()> {
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        sqlx::query("DELETE FROM memos_dream_signals WHERE workspace=? AND user_id=? AND cube_id=? AND sequence<=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(through).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }
    /// Read the durable delivery under the same ACL used for cancellation.
    pub async fn scheduler_cancellation_payload(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        id: &str,
    ) -> DatabaseResult<Option<Value>> {
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let raw: Option<String> = sqlx::query_scalar("SELECT payload FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(id).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        raw.map(|raw| {
            serde_json::from_str(&raw)
                .map_err(|_| DatabaseError::InvalidInput("corrupt cancellation payload".into()))
        })
        .transpose()
    }
    /// Authorized durable cancellation revokes delivery ownership atomically.
    pub async fn request_scheduler_cancellation(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        id: &str,
        now: i64,
    ) -> DatabaseResult<bool> {
        if id.trim().is_empty() {
            return Err(DatabaseError::InvalidInput(
                "empty cancellation task".into(),
            ));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let raw: Option<String> = sqlx::query_scalar(
            "SELECT payload FROM memos_task_status WHERE workspace=? AND user_id=? AND task_id=?",
        )
        .bind(&access.workspace_id)
        .bind(user)
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(DatabaseError::Sqlite)?;
        let Some(raw) = raw else {
            return Ok(false);
        };
        let status: Value = serde_json::from_str(&raw)
            .map_err(|_| DatabaseError::InvalidInput("corrupt cancellation status".into()))?;
        if status["mem_cube_id"].as_str() != Some(cube) {
            return Ok(false);
        }
        if matches!(status["status"].as_str(), Some("completed" | "cancelled")) {
            tx.commit().await.map_err(DatabaseError::Sqlite)?;
            return Ok(true);
        }
        sqlx::query("DELETE FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?").bind(&access.workspace_id).bind(user).bind(cube).bind(id).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        Self::change_task_status_in_transaction(&mut tx, access, user, id, json!({"status":"cancelled","cancelled_at":timestamp(now)?,"error":null,"retry_at":null}), false, false, now).await?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }
    /// Invalidate the shared timer after new graph work, retaining queue backlog
    /// protection. No clock row means the first scheduling pass is already due.
    pub async fn request_structure_optimization(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<()> {
        let user = access.user_id.as_deref().ok_or_else(|| {
            DatabaseError::InvalidInput("structure notification requires user".into())
        })?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        Self::mark_structure_dirty_in_transaction(&mut tx, access, cube).await?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    pub(crate) async fn mark_structure_dirty_in_transaction(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<()> {
        // Scheduling validates interval <=86400 and now>=0; this sentinel is
        // therefore due immediately even with a backward wall-clock change.
        sqlx::query("UPDATE memos_optimizer_clock SET last_enqueued=-86400 WHERE workspace=? AND user_id=? AND cube_id=?").bind(&access.workspace_id).bind(&access.user_id).bind(cube).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("UPDATE memos_optimizer_preparations SET dirty=1 WHERE workspace=? AND user_id=? AND cube_id=?").bind(&access.workspace_id).bind(&access.user_id).bind(cube).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }
    /// Durable shared clock prevents separate GUI/CLI workers from duplicating
    /// the same periodic optimization. Clock and both scope tasks commit together.
    /// Advisory preflight only; enqueue repeats both checks atomically.
    pub async fn structure_optimization_due(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        now: i64,
        interval: i64,
    ) -> DatabaseResult<bool> {
        if now < 0 || !(1..=86400).contains(&interval) {
            return Err(DatabaseError::InvalidInput(
                "invalid optimizer schedule".into(),
            ));
        }
        let user = access.user_id.as_deref().ok_or_else(|| {
            DatabaseError::InvalidInput("optimizer schedule requires user".into())
        })?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let preparing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_optimizer_preparations WHERE workspace=? AND user_id=? AND cube_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if preparing > 0 {
            return Ok(true);
        }
        let last: Option<i64> = sqlx::query_scalar("SELECT last_enqueued FROM memos_optimizer_clock WHERE workspace=? AND user_id=? AND cube_id=?").bind(&access.workspace_id).bind(user).bind(cube).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id=? AND json_extract(payload,'$.label') IN ('graph_optimize','tree_optimize','postgres_optimize','polardb_optimize')").bind(&access.workspace_id).bind(user).bind(cube).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        Ok(!last.is_some_and(|last| now < last.saturating_add(interval)) && pending == 0)
    }
    pub async fn enqueue_due_structure_optimization(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        now: i64,
        interval: i64,
        tasks: &[Value],
    ) -> DatabaseResult<bool> {
        Ok(self
            .schedule_structure_optimization(access, cube, now, interval, tasks, false)
            .await?
            .is_some())
    }
    /// Persist immutable IDs/payloads before remote registration. Retrying after
    /// a process exit returns the winning preparation, never new task IDs.
    pub async fn prepare_due_polardb_optimization(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        now: i64,
        interval: i64,
        tasks: &[Value],
    ) -> DatabaseResult<Option<Vec<Value>>> {
        if tasks.is_empty() || tasks.iter().any(|task| task["label"] != "polardb_optimize") {
            return Err(DatabaseError::InvalidInput(
                "PolarDB preparation requires optimizer tasks".into(),
            ));
        }
        self.schedule_structure_optimization(access, cube, now, interval, tasks, true)
            .await
    }
    async fn schedule_structure_optimization(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        now: i64,
        interval: i64,
        tasks: &[Value],
        prepare: bool,
    ) -> DatabaseResult<Option<Vec<Value>>> {
        let cube_backend = tasks.first().is_some_and(|task| {
            matches!(
                task["label"].as_str(),
                Some("postgres_optimize" | "polardb_optimize")
            )
        });
        let cube_label = tasks
            .first()
            .and_then(|task| task["label"].as_str())
            .unwrap_or("");
        if now < 0
            || interval < 1
            || interval > 86400
            || if cube_backend {
                tasks.is_empty() || tasks.len() > 1000 || tasks.len() % 2 != 0
            } else {
                tasks.len() != 2
            }
        {
            return Err(DatabaseError::InvalidInput(
                "invalid optimizer schedule".into(),
            ));
        }
        let user = access.user_id.as_deref().ok_or_else(|| {
            DatabaseError::InvalidInput("optimizer schedule requires user".into())
        })?;
        let remote = tasks[0]["label"] == "tree_optimize";
        let mut targets = std::collections::BTreeSet::new();
        let mut task_ids = std::collections::BTreeSet::new();
        for (index, task) in tasks.iter().enumerate() {
            Self::validate_scheduler_payload(task)?;
            if !task_ids.insert(task["item_id"].as_str().unwrap_or("")) {
                return Err(DatabaseError::InvalidInput(
                    "duplicate optimizer task ID".into(),
                ));
            }
            let scope = ["LongTermMemory", "UserMemory"][index % 2];
            let content = task["content"].as_str().unwrap_or("");
            let scope_valid = if cube_backend {
                serde_json::from_str::<Value>(content)
                    .ok()
                    .is_some_and(|value| {
                        let valid = value["memory_type"] == scope
                            && value["cube_id"].as_str().is_some_and(|s| !s.is_empty())
                            && matches!(value["slot"].as_str(), Some("text" | "preference"))
                            && value["candidate_limit"]
                                .as_u64()
                                .is_some_and(|n| (20..=10000).contains(&n))
                            && value["target_binding"].as_str().is_some_and(|s| {
                                s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                            });
                        if index % 2 == 0 {
                            valid
                                && targets.insert((
                                    value["cube_id"].clone().to_string(),
                                    value["slot"].clone().to_string(),
                                ))
                        } else {
                            let previous = serde_json::from_str::<Value>(
                                tasks[index - 1]["content"].as_str().unwrap_or(""),
                            )
                            .unwrap_or(Value::Null);
                            valid
                                && ["cube_id", "slot", "target_binding", "candidate_limit"]
                                    .iter()
                                    .all(|key| value[*key] == previous[*key])
                        }
                    })
            } else if remote {
                serde_json::from_str::<Value>(content)
                    .ok()
                    .is_some_and(|value| {
                        value["operation"] == "optimize"
                            && value["scope"] == scope
                            && value["user_name"].as_str().is_some_and(|s| !s.is_empty())
                            && value["graph_binding"].as_str().is_some_and(|s| {
                                s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
                            })
                    })
            } else {
                serde_json::from_str::<String>(content).ok().as_deref() == Some(scope)
            };
            if task["label"]
                != if cube_backend {
                    cube_label
                } else if remote {
                    "tree_optimize"
                } else {
                    "graph_optimize"
                }
                || task["user_id"].as_str() != Some(user)
                || task["mem_cube_id"].as_str() != Some(cube)
                || !scope_valid
            {
                return Err(DatabaseError::InvalidInput(
                    "invalid optimizer scope task".into(),
                ));
            }
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let prepared: Option<String> = sqlx::query_scalar("SELECT payload FROM memos_optimizer_preparations WHERE workspace=? AND user_id=? AND cube_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if let Some(raw) = prepared {
            if !prepare {
                return Ok(None);
            }
            let tasks = serde_json::from_str(&raw)
                .map_err(|_| DatabaseError::InvalidInput("corrupt optimizer preparation".into()))?;
            tx.commit().await.map_err(DatabaseError::Sqlite)?;
            return Ok(Some(tasks));
        }
        let last:Option<i64>=sqlx::query_scalar("SELECT last_enqueued FROM memos_optimizer_clock WHERE workspace=? AND user_id=? AND cube_id=?").bind(&access.workspace_id).bind(user).bind(cube).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if last.is_some_and(|last| now < last.saturating_add(interval)) {
            return Ok(None);
        }
        let pending:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id=? AND json_extract(payload,'$.label') IN ('graph_optimize','tree_optimize','postgres_optimize','polardb_optimize')").bind(&access.workspace_id).bind(user).bind(cube).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if pending > 0 {
            return Ok(None);
        }
        if prepare {
            sqlx::query("INSERT INTO memos_optimizer_preparations(workspace,user_id,cube_id,payload) VALUES(?,?,?,?)")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(serde_json::to_string(tasks).map_err(|_| DatabaseError::InvalidInput("invalid optimizer preparation".into()))?)
                .execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            tx.commit().await.map_err(DatabaseError::Sqlite)?;
            return Ok(Some(tasks.to_vec()));
        }
        for task in tasks {
            Self::enqueue_scheduler_task_in_transaction(&mut tx, access, task).await?;
        }
        sqlx::query("INSERT INTO memos_optimizer_clock(workspace,user_id,cube_id,last_enqueued) VALUES(?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO UPDATE SET last_enqueued=excluded.last_enqueued").bind(&access.workspace_id).bind(user).bind(cube).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(Some(tasks.to_vec()))
    }
    /// After remote registration succeeds, publish all tasks and consume the
    /// preparation in one SQLite transaction. No worker sees partial batches.
    pub async fn commit_prepared_polardb_optimization(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        now: i64,
        tasks: &[Value],
    ) -> DatabaseResult<bool> {
        if now < 0 {
            return Err(DatabaseError::InvalidInput(
                "invalid optimizer timestamp".into(),
            ));
        }
        let user = access.user_id.as_deref().ok_or_else(|| {
            DatabaseError::InvalidInput("optimizer preparation requires user".into())
        })?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let row: Option<(String, i64)> = sqlx::query_as("SELECT payload,dirty FROM memos_optimizer_preparations WHERE workspace=? AND user_id=? AND cube_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let Some((raw, dirty)) = row else {
            return Ok(false);
        };
        let expected: Vec<Value> = serde_json::from_str(&raw)
            .map_err(|_| DatabaseError::InvalidInput("corrupt optimizer preparation".into()))?;
        if expected != tasks {
            return Err(DatabaseError::InvalidInput(
                "optimizer preparation changed".into(),
            ));
        }
        for task in tasks {
            Self::enqueue_scheduler_task_in_transaction(&mut tx, access, task).await?;
        }
        sqlx::query("INSERT INTO memos_optimizer_clock(workspace,user_id,cube_id,last_enqueued) VALUES(?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO UPDATE SET last_enqueued=excluded.last_enqueued")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(if dirty != 0 { -86400 } else { now }).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("DELETE FROM memos_optimizer_preparations WHERE workspace=? AND user_id=? AND cube_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }
    /// Durable FIFO enqueue. Reusing an ID with different contents is a conflict.
    pub async fn enqueue_scheduler_task(
        &self,
        access: &MemoryAccessContext,
        payload: &Value,
    ) -> DatabaseResult<()> {
        self.enqueue_scheduler_tasks(access, std::slice::from_ref(payload))
            .await
    }
    pub async fn enqueue_scheduler_tasks(
        &self,
        access: &MemoryAccessContext,
        payloads: &[Value],
    ) -> DatabaseResult<()> {
        if payloads.len() > 1000 {
            return Err(DatabaseError::InvalidInput(
                "scheduler enqueue batch exceeds limit".into(),
            ));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        for payload in payloads {
            Self::enqueue_scheduler_task_in_transaction(&mut tx, access, payload).await?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    pub(crate) async fn enqueue_scheduler_task_in_transaction(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        access: &MemoryAccessContext,
        payload: &Value,
    ) -> DatabaseResult<()> {
        Self::validate_scheduler_payload(payload)?;
        let user = payload["user_id"]
            .as_str()
            .ok_or_else(|| DatabaseError::InvalidInput("missing task user".into()))?;
        let cube = payload["mem_cube_id"]
            .as_str()
            .ok_or_else(|| DatabaseError::InvalidInput("missing task cube".into()))?;
        let id = payload["item_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| DatabaseError::InvalidInput("missing task id".into()))?;
        if payload["label"].as_str().is_none_or(str::is_empty) || !payload["content"].is_string() {
            return Err(DatabaseError::InvalidInput("invalid task payload".into()));
        }
        authorize(access, user)?;
        Self::authorize_scheduler_cube(tx, access, user, cube).await?;
        let existing: Option<String> = sqlx::query_scalar(
            "SELECT payload FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND task_id=?",
        )
        .bind(&access.workspace_id)
        .bind(user)
        .bind(id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(DatabaseError::Sqlite)?;
        if let Some(existing) = existing {
            if serde_json::from_str::<Value>(&existing).ok().as_ref() != Some(payload) {
                return Err(DatabaseError::InvalidInput(
                    "scheduler task id conflict".into(),
                ));
            }
        } else {
            let cancelled_cube: Option<String> = sqlx::query_scalar("SELECT json_extract(payload,'$.mem_cube_id') FROM memos_task_status WHERE workspace=? AND user_id=? AND task_id=? AND json_extract(payload,'$.status')='cancelled'")
                .bind(&access.workspace_id).bind(user).bind(id).fetch_optional(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
            if let Some(cancelled_cube) = cancelled_cube {
                if cancelled_cube != cube {
                    return Err(DatabaseError::InvalidInput(
                        "cancelled scheduler task scope conflict".into(),
                    ));
                }
                return Ok(());
            }
            sqlx::query("INSERT INTO memos_pending_tasks(workspace,user_id,cube_id,task_id,payload) VALUES(?,?,?,?,?)")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(id).bind(payload.to_string()).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
            let now = chrono::Utc::now().timestamp();
            let mut status = json!({"status":"waiting","task_type":payload["label"],"mem_cube_id":cube,"submitted_at":timestamp(now)?});
            if let Some(business) = payload["task_id"].as_str().filter(|id| !id.is_empty()) {
                status["business_task_id"] = json!(business);
            }
            Self::change_task_status_in_transaction(tx, access, user, id, status, true, false, now)
                .await?;
        }
        Ok(())
    }
    fn validate_scheduler_payload(payload: &Value) -> DatabaseResult<()> {
        let invalid = || DatabaseError::InvalidInput("invalid scheduler payload shape".into());
        for field in ["item_id", "user_id", "mem_cube_id", "label"] {
            if payload[field]
                .as_str()
                .is_none_or(|value| value.trim().is_empty())
            {
                return Err(invalid());
            }
        }
        if !payload["content"].is_string() {
            return Err(invalid());
        }
        for field in [
            "session_id",
            "trace_id",
            "redis_message_id",
            "stream_key",
            "user_name",
        ] {
            if payload.get(field).is_some_and(|value| !value.is_string()) {
                return Err(invalid());
            }
        }
        for field in ["task_id", "api_path"] {
            if payload
                .get(field)
                .is_some_and(|value| !value.is_null() && !value.is_string())
            {
                return Err(invalid());
            }
        }
        for field in ["info", "user_context"] {
            if payload
                .get(field)
                .is_some_and(|value| !value.is_null() && !value.is_object())
            {
                return Err(invalid());
            }
        }
        if payload
            .get("chat_history")
            .is_some_and(|value| !value.is_null() && !value.is_array())
        {
            return Err(invalid());
        }
        if let Some(context) = payload.get("user_context").filter(|value| !value.is_null()) {
            for field in [
                "user_id",
                "mem_cube_id",
                "session_id",
                "manager_user_id",
                "project_id",
            ] {
                if context
                    .get(field)
                    .is_some_and(|value| !value.is_null() && !value.is_string())
                {
                    return Err(invalid());
                }
            }
            if let Some(operations) = context.get("operation").filter(|value| !value.is_null()) {
                for operation in operations.as_array().ok_or_else(invalid)? {
                    if !operation.is_object()
                        || operation
                            .get("mem_cube_id")
                            .is_some_and(|value| !value.is_null() && !value.is_string())
                    {
                        return Err(invalid());
                    }
                    if let Some(permissions) = operation
                        .get("permissions")
                        .filter(|value| !value.is_null())
                    {
                        if permissions
                            .as_array()
                            .ok_or_else(invalid)?
                            .iter()
                            .any(|value| {
                                !matches!(
                                    value.as_str(),
                                    Some("read" | "write" | "delete" | "execute")
                                )
                            })
                        {
                            return Err(invalid());
                        }
                    }
                }
            }
        }
        if let Some(value) = payload.get("timestamp") {
            let value = value.as_str().ok_or_else(invalid)?;
            if chrono::DateTime::parse_from_rfc3339(value).is_err()
                && chrono::NaiveDateTime::parse_from_str(value, "%Y-%m-%dT%H:%M:%S%.f").is_err()
            {
                return Err(invalid());
            }
        }
        Ok(())
    }
    pub(crate) async fn authorize_scheduler_cube(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
    ) -> DatabaseResult<()> {
        authorize(access, user)?;
        let allowed:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes c JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=? AND u.is_active=1 WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1 AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))")
            .bind(user).bind(&access.workspace_id).bind(cube).fetch_one(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        if allowed == 0 {
            return Err(DatabaseError::InvalidInput(
                "scheduler cube access denied".into(),
            ));
        }
        Ok(())
    }
    /// Claim with expiring ownership: a restarted worker can recover abandoned tasks.
    pub async fn claim_scheduler_tasks(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        token: &str,
        now: i64,
        lease_seconds: i64,
        limit: usize,
    ) -> DatabaseResult<Vec<Value>> {
        self.claim_scheduler_tasks_for_labels(
            access,
            user,
            cube,
            token,
            now,
            lease_seconds,
            limit,
            None,
        )
        .await
    }
    pub async fn claim_scheduler_tasks_for_labels(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        token: &str,
        now: i64,
        lease_seconds: i64,
        limit: usize,
        labels: Option<&[String]>,
    ) -> DatabaseResult<Vec<Value>> {
        self.claim_scheduler_tasks_with_priorities(
            access,
            user,
            cube,
            token,
            now,
            lease_seconds,
            limit,
            labels,
            None,
        )
        .await
    }
    pub async fn claim_scheduler_tasks_with_priorities(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        token: &str,
        now: i64,
        lease_seconds: i64,
        limit: usize,
        labels: Option<&[String]>,
        priorities: Option<&std::collections::BTreeMap<String, u8>>,
    ) -> DatabaseResult<Vec<Value>> {
        if token.is_empty() || lease_seconds <= 0 || limit == 0 || limit > 1000 {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler lease".into(),
            ));
        }
        if priorities.is_some_and(|values| {
            values.len() > 1000
                || values
                    .iter()
                    .any(|(label, priority)| label.trim().is_empty() || !(1..=3).contains(priority))
        }) {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler priorities".into(),
            ));
        }
        let priorities = priorities.map(|values| json!(values).to_string());
        if labels.is_some_and(|labels| {
            labels.len() > 1000 || labels.iter().any(|label| label.trim().is_empty())
        }) {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler label filter".into(),
            ));
        }
        let labels = labels.map(|labels| serde_json::json!(labels).to_string());
        timestamp(now)?;
        let until = now
            .checked_add(lease_seconds)
            .ok_or_else(|| DatabaseError::InvalidInput("scheduler lease overflow".into()))?;
        timestamp(until)?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let rows:Vec<(i64,String,String)>=sqlx::query_as("SELECT sequence,task_id,payload FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id=? AND lease_until<=? AND (? IS NULL OR json_extract(payload,'$.label') IN (SELECT value FROM json_each(?))) ORDER BY COALESCE((SELECT CAST(value AS INTEGER) FROM json_each(?) WHERE key=json_extract(memos_pending_tasks.payload,'$.label')),3),sequence LIMIT ?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(now).bind(&labels).bind(&labels).bind(&priorities).bind(limit as i64).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut result = Vec::new();
        for (sequence, stored_id, payload) in rows {
            let value: Value = serde_json::from_str(&payload).map_err(|_| {
                DatabaseError::InvalidInput("corrupt pending scheduler task".into())
            })?;
            Self::validate_scheduler_payload(&value)?;
            let id = value["item_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| {
                    DatabaseError::InvalidInput("corrupt pending scheduler id".into())
                })?;
            if id != stored_id
                || value["user_id"].as_str() != Some(user)
                || value["mem_cube_id"].as_str() != Some(cube)
                || value["label"].as_str().is_none_or(str::is_empty)
                || !value["content"].is_string()
            {
                return Err(DatabaseError::InvalidInput(
                    "corrupt pending scheduler ownership or payload".into(),
                ));
            }
            sqlx::query(
                "UPDATE memos_pending_tasks SET lease_token=?,lease_until=? WHERE sequence=?",
            )
            .bind(token)
            .bind(until)
            .bind(sequence)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
            Self::change_task_status_in_transaction(&mut tx,access,user,id,json!({"status":"in_progress","started_at":timestamp(now)?,"error":null,"failed_at":null,"retry_at":null,"completed_at":null}),false,false,now).await?;
            result.push(value);
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(result)
    }
    /// Validate immutable payloads and renew a claimed group in one transaction.
    pub async fn renew_scheduler_tasks_with_payloads(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        payloads: &[Value],
        token: &str,
        now: i64,
        lease_seconds: i64,
    ) -> DatabaseResult<bool> {
        if token.is_empty() || lease_seconds <= 0 || payloads.is_empty() || payloads.len() > 1000 {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler payload renewal".into(),
            ));
        }
        timestamp(now)?;
        let until = now
            .checked_add(lease_seconds)
            .ok_or_else(|| DatabaseError::InvalidInput("scheduler lease overflow".into()))?;
        timestamp(until)?;
        let mut ids = std::collections::HashSet::new();
        for payload in payloads {
            let id = payload["item_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| DatabaseError::InvalidInput("missing scheduler id".into()))?;
            if !ids.insert(id)
                || payload["user_id"].as_str() != Some(user)
                || payload["mem_cube_id"].as_str() != Some(cube)
            {
                return Err(DatabaseError::InvalidInput(
                    "scheduler payload scope or duplicate id".into(),
                ));
            }
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        for payload in payloads {
            let id = payload["item_id"].as_str().unwrap();
            let stored:Option<String>=sqlx::query_scalar("SELECT payload FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND lease_token=? AND lease_until>?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(id).bind(token).bind(now).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            if stored
                .as_deref()
                .and_then(|stored| serde_json::from_str::<Value>(stored).ok())
                .as_ref()
                != Some(payload)
            {
                tx.rollback().await.map_err(DatabaseError::Sqlite)?;
                return Ok(false);
            }
            sqlx::query("UPDATE memos_pending_tasks SET lease_until=MAX(lease_until,?) WHERE workspace=? AND user_id=? AND task_id=?")
                .bind(until).bind(&access.workspace_id).bind(user).bind(id).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }
    /// Extend a live lease without shortening it; expired owners must reclaim first.
    pub async fn renew_scheduler_task(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        id: &str,
        token: &str,
        now: i64,
        lease_seconds: i64,
    ) -> DatabaseResult<bool> {
        if token.is_empty() || lease_seconds <= 0 {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler renewal".into(),
            ));
        }
        timestamp(now)?;
        let until = now
            .checked_add(lease_seconds)
            .ok_or_else(|| DatabaseError::InvalidInput("scheduler lease overflow".into()))?;
        timestamp(until)?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let renewed=sqlx::query("UPDATE memos_pending_tasks SET lease_until=MAX(lease_until,?) WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND lease_token=? AND lease_until>?")
            .bind(until).bind(&access.workspace_id).bind(user).bind(cube).bind(id).bind(token).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()==1;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(renewed)
    }
    /// Persist failure and release ownership with a retry delay, atomically for a group.
    pub async fn fail_scheduler_tasks(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        ids: &[String],
        token: &str,
        error: &str,
        now: i64,
        retry_delay: i64,
    ) -> DatabaseResult<bool> {
        if token.is_empty()
            || error.is_empty()
            || retry_delay < 0
            || ids.is_empty()
            || ids.len() > 1000
            || ids.iter().any(String::is_empty)
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler failure batch".into(),
            ));
        }
        timestamp(now)?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        for id in ids {
            let previous_retries: Option<i64> = sqlx::query_scalar(
                "SELECT CAST(json_extract(payload,'$.retry_count') AS INTEGER) FROM memos_task_status WHERE workspace=? AND user_id=? AND task_id=?",
            )
            .bind(&access.workspace_id)
            .bind(user)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
            let previous_retries = previous_retries.unwrap_or(0).max(0) as u64;
            let retry_at = now
                .checked_add(retry_backoff_delay(retry_delay, previous_retries))
                .ok_or_else(|| DatabaseError::InvalidInput("scheduler retry overflow".into()))?;
            timestamp(retry_at)?;
            let changed=sqlx::query("UPDATE memos_pending_tasks SET lease_token=NULL,lease_until=? WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND lease_token=? AND lease_until>?")
                .bind(retry_at).bind(&access.workspace_id).bind(user).bind(cube).bind(id).bind(token).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected();
            if changed != 1 {
                tx.rollback().await.map_err(DatabaseError::Sqlite)?;
                return Ok(false);
            }
            Self::change_task_status_in_transaction(&mut tx,access,user,id,json!({"status":"failed","error":error,"failed_at":timestamp(now)?,"retry_at":timestamp(retry_at)?,"retry_count":previous_retries.saturating_add(1)}),false,false,now).await?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }
    /// Complete a group atomically: one stale/missing lease preserves every member.
    pub async fn acknowledge_scheduler_tasks(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        ids: &[String],
        token: &str,
        now: i64,
    ) -> DatabaseResult<bool> {
        self.finish_scheduler_tasks(access, user, cube, ids, token, now, false)
            .await
    }
    pub async fn cancel_claimed_scheduler_tasks(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        ids: &[String],
        token: &str,
        now: i64,
    ) -> DatabaseResult<bool> {
        self.finish_scheduler_tasks(access, user, cube, ids, token, now, true)
            .await
    }
    async fn finish_scheduler_tasks(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        ids: &[String],
        token: &str,
        now: i64,
        cancelled: bool,
    ) -> DatabaseResult<bool> {
        if token.is_empty()
            || ids.is_empty()
            || ids.len() > 1000
            || ids.iter().any(String::is_empty)
            || ids.iter().collect::<std::collections::HashSet<_>>().len() != ids.len()
        {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler acknowledgment batch".into(),
            ));
        }
        timestamp(now)?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        for id in ids {
            let deleted=sqlx::query("DELETE FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND lease_token=? AND lease_until>?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(id).bind(token).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected();
            if deleted != 1 {
                tx.rollback().await.map_err(DatabaseError::Sqlite)?;
                return Ok(false);
            }
            Self::change_task_status_in_transaction(
                &mut tx,
                access,
                user,
                id,
                if cancelled { json!({"status":"cancelled","cancelled_at":timestamp(now)?,"retry_at":null,"error":null}) } else { json!({"status":"completed","completed_at":timestamp(now)?}) },
                false,
                false,
                now,
            )
            .await?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }
    /// Only the live lease owner can acknowledge; stale workers cannot erase retries.
    pub async fn acknowledge_scheduler_task(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        id: &str,
        token: &str,
        now: i64,
    ) -> DatabaseResult<bool> {
        if token.is_empty() {
            return Err(DatabaseError::InvalidInput(
                "empty scheduler lease token".into(),
            ));
        }
        timestamp(now)?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let deleted=sqlx::query("DELETE FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND lease_token=? AND lease_until>?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(id).bind(token).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()==1;
        if deleted {
            Self::change_task_status_in_transaction(
                &mut tx,
                access,
                user,
                id,
                json!({"status":"completed","completed_at":timestamp(now)?}),
                false,
                false,
                now,
            )
            .await?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(deleted)
    }
    pub async fn activation_cache(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
    ) -> DatabaseResult<Option<(u64, Value)>> {
        authorize(access, user)?;
        if !self.memos_cube_access(access, cube).await? {
            return Err(DatabaseError::InvalidInput(
                "activation cube access denied".into(),
            ));
        }
        let row:Option<(i64,String)>=sqlx::query_as("SELECT version,payload FROM memos_activation_cache WHERE workspace=? AND user_id=? AND cube_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).fetch_optional(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        row.map(|(version, payload)| {
            Ok((
                u64::try_from(version).map_err(|_| {
                    DatabaseError::InvalidInput("corrupt activation version".into())
                })?,
                serde_json::from_str(&payload).map_err(|_| {
                    DatabaseError::InvalidInput("corrupt activation payload".into())
                })?,
            ))
        })
        .transpose()
    }
    /// Persist cache and log in one transaction; stale extraction never overwrites newer state.
    pub async fn replace_activation_cache(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        expected: u64,
        payload: &Value,
        event: &Value,
    ) -> DatabaseResult<u64> {
        self.replace_activation_cache_with_event(access, user, cube, expected, payload, Some(event))
            .await
    }
    pub async fn replace_activation_cache_with_event(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        expected: u64,
        payload: &Value,
        event: Option<&Value>,
    ) -> DatabaseResult<u64> {
        authorize(access, user)?;
        let deleted = payload["activation_deleted"] == true
            && payload["cube_items"].as_array().is_some_and(Vec::is_empty)
            && payload["cache"].is_null()
            && payload["composed_text_memory"].as_str() == Some("")
            && payload["text_memories"]
                .as_array()
                .is_some_and(Vec::is_empty);
        let collection = payload["cube_items"]
            .as_array()
            .is_some_and(|items| !items.is_empty());
        if (payload["activation_deleted"] == true && !deleted)
            || (!deleted
                && !collection
                && payload["composed_text_memory"]
                    .as_str()
                    .is_none_or(str::is_empty))
            || !payload["composed_text_memory"].is_string()
            || payload["text_memories"]
                .as_array()
                .is_none_or(|rows| rows.iter().any(|row| !row.is_string()))
            || (!deleted && payload.get("cache").is_none_or(Value::is_null))
            || payload["timestamp"]
                .as_str()
                .is_none_or(|value| chrono::DateTime::parse_from_rfc3339(value).is_err())
            || payload
                .get("last_activation_check_at")
                .is_some_and(|value| {
                    value
                        .as_str()
                        .is_none_or(|text| chrono::DateTime::parse_from_rfc3339(text).is_err())
                })
            || event.is_some_and(|event| {
                event["user_id"].as_str() != Some(user)
                    || event["mem_cube_id"].as_str() != Some(cube)
                    || event["item_id"].as_str().is_none_or(str::is_empty)
            })
        {
            return Err(DatabaseError::InvalidInput(
                "invalid activation payload or event".into(),
            ));
        }
        let expected = i64::try_from(expected)
            .map_err(|_| DatabaseError::InvalidInput("activation version overflow".into()))?;
        let next = expected
            .checked_add(1)
            .ok_or_else(|| DatabaseError::InvalidInput("activation version overflow".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let allowed:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes c JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=? AND u.is_active=1 WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1 AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))")
            .bind(user).bind(&access.workspace_id).bind(cube).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if allowed == 0 {
            return Err(DatabaseError::InvalidInput(
                "activation cube access denied".into(),
            ));
        }
        let affected = if expected == 0 {
            sqlx::query("INSERT INTO memos_activation_cache(workspace,user_id,cube_id,version,payload) VALUES(?,?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO NOTHING")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(next).bind(payload.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        } else {
            sqlx::query("UPDATE memos_activation_cache SET version=?,payload=? WHERE workspace=? AND user_id=? AND cube_id=? AND version=?")
                .bind(next).bind(payload.to_string()).bind(&access.workspace_id).bind(user).bind(cube).bind(expected).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        };
        if affected != 1 {
            return Err(DatabaseError::InvalidInput(
                "activation version conflict".into(),
            ));
        }
        if let Some(event) = event {
            sqlx::query("INSERT INTO memos_event_logs(workspace,user_id,cube_id,event_id,payload) VALUES(?,?,?,?,?)")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(event["item_id"].as_str().unwrap()).bind(event.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(next as u64)
    }
    pub async fn working_monitor(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
    ) -> DatabaseResult<Option<(u64, Value)>> {
        self.monitor_state(access, user, cube, false).await
    }
    pub async fn activation_monitor(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
    ) -> DatabaseResult<Option<(u64, Value)>> {
        self.monitor_state(access, user, cube, true).await
    }
    async fn monitor_state(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        activation: bool,
    ) -> DatabaseResult<Option<(u64, Value)>> {
        authorize(access, user)?;
        if !self.memos_cube_access(access, cube).await? {
            return Err(DatabaseError::InvalidInput(
                "working monitor cube access denied".into(),
            ));
        }
        let table = if activation {
            "memos_activation_monitor"
        } else {
            "memos_working_monitor"
        };
        let row: Option<(i64, String)> = sqlx::query_as(&format!(
            "SELECT version,payload FROM {table} WHERE workspace=? AND user_id=? AND cube_id=?"
        ))
        .bind(&access.workspace_id)
        .bind(user)
        .bind(cube)
        .fetch_optional(&self.pool)
        .await
        .map_err(DatabaseError::Sqlite)?;
        row.map(|(version, payload)| {
            Ok((
                u64::try_from(version).map_err(|_| {
                    DatabaseError::InvalidInput("corrupt working monitor version".into())
                })?,
                serde_json::from_str(&payload)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt working monitor".into()))?,
            ))
        })
        .transpose()
    }
    /// Compare-and-swap persistent monitor state. Zero means no existing snapshot.
    pub async fn replace_working_monitor(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        expected: u64,
        payload: &Value,
    ) -> DatabaseResult<u64> {
        self.replace_working_monitor_with_snapshots(access, user, cube, expected, payload, None)
            .await
    }
    pub async fn replace_working_monitor_with_snapshots(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        expected: u64,
        payload: &Value,
        snapshots: Option<&[crate::MemoryEntry]>,
    ) -> DatabaseResult<u64> {
        self.replace_working_monitor_with_events(
            access,
            user,
            cube,
            expected,
            payload,
            snapshots,
            &[],
        )
        .await
    }
    pub async fn replace_working_monitor_with_events(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        expected: u64,
        payload: &Value,
        snapshots: Option<&[crate::MemoryEntry]>,
        events: &[Value],
    ) -> DatabaseResult<u64> {
        self.replace_monitor_state(
            access, user, cube, expected, payload, snapshots, events, false, None,
        )
        .await
    }
    pub async fn replace_activation_monitor(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        expected: u64,
        payload: &Value,
        snapshots: &[crate::MemoryEntry],
    ) -> DatabaseResult<u64> {
        self.replace_monitor_state(
            access,
            user,
            cube,
            expected,
            payload,
            Some(snapshots),
            &[],
            true,
            None,
        )
        .await
    }
    pub async fn replace_activation_monitor_from_working(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        expected: u64,
        working_version: u64,
        payload: &Value,
        snapshots: &[crate::MemoryEntry],
    ) -> DatabaseResult<u64> {
        self.replace_monitor_state(
            access,
            user,
            cube,
            expected,
            payload,
            Some(snapshots),
            &[],
            true,
            Some(working_version),
        )
        .await
    }
    async fn replace_monitor_state(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        expected: u64,
        payload: &Value,
        snapshots: Option<&[crate::MemoryEntry]>,
        events: &[Value],
        activation: bool,
        working_version: Option<u64>,
    ) -> DatabaseResult<u64> {
        authorize(access, user)?;
        for event in events {
            if event["user_id"].as_str() != Some(user)
                || event["mem_cube_id"].as_str() != Some(cube)
                || event["item_id"].as_str().is_none_or(str::is_empty)
            {
                return Err(DatabaseError::InvalidInput(
                    "invalid working replacement event".into(),
                ));
            }
        }
        if payload["user_id"].as_str() != Some(user)
            || payload["mem_cube_id"].as_str() != Some(cube)
            || !payload["memories"].is_array()
        {
            return Err(DatabaseError::InvalidInput(
                "working monitor ownership or schema mismatch".into(),
            ));
        }
        if payload.get("last_retrieval_at").is_some_and(|value| {
            value
                .as_str()
                .is_none_or(|text| chrono::DateTime::parse_from_rfc3339(text).is_err())
        }) {
            return Err(DatabaseError::InvalidInput(
                "invalid working monitor retrieval timestamp".into(),
            ));
        }
        let expected = i64::try_from(expected)
            .map_err(|_| DatabaseError::InvalidInput("working monitor version overflow".into()))?;
        let next = expected.checked_add(1).ok_or_else(|| {
            DatabaseError::InvalidInput("working monitor version overflow".into())
        })?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let allowed:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes c JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=? AND u.is_active=1 WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1 AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))")
            .bind(user).bind(&access.workspace_id).bind(cube).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if allowed == 0 {
            return Err(DatabaseError::InvalidInput(
                "working monitor cube access denied".into(),
            ));
        }
        if let Some(expected) = working_version {
            let expected = i64::try_from(expected).map_err(|_| {
                DatabaseError::InvalidInput("source working version overflow".into())
            })?;
            let actual:Option<i64>=sqlx::query_scalar("SELECT version FROM memos_working_monitor WHERE workspace=? AND user_id=? AND cube_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            if actual.unwrap_or(0) != expected {
                return Err(DatabaseError::InvalidInput(
                    "source working monitor version conflict".into(),
                ));
            }
        }
        if let Some(snapshots) = snapshots {
            for monitor in payload["memories"].as_array().unwrap() {
                let id = monitor["tree_memory_item"]["id"].as_str().ok_or_else(|| {
                    DatabaseError::InvalidInput("working monitor missing canonical id".into())
                })?;
                let matches = snapshots
                    .iter()
                    .filter(|entry| entry.id == id)
                    .collect::<Vec<_>>();
                if matches.len() != 1
                    || !matches[0].is_authorized_for(access)
                    || matches[0].metadata["mem_cube_id"].as_str() != Some(cube)
                {
                    return Err(DatabaseError::InvalidInput(
                        "working monitor snapshot access denied".into(),
                    ));
                }
                let entry = matches[0];
                if monitor["memory_text"].as_str() != Some(entry.value.as_str())
                    || monitor["tree_memory_item"]["memory"].as_str() != Some(entry.value.as_str())
                    || monitor["tree_memory_item"]["metadata"] != entry.metadata
                {
                    return Err(DatabaseError::InvalidInput(
                        "monitor content does not match canonical snapshot".into(),
                    ));
                }
                let count:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memories WHERE id=? AND value=? AND metadata_json=? AND workspace_id=? AND owner_user_id IS ? AND owner_agent_id IS ? AND thread_id=? AND scope=? AND deleted_at IS NULL AND (expires_at=0 OR expires_at IS NULL OR expires_at>?)")
                    .bind(id).bind(&entry.value).bind(entry.metadata.to_string()).bind(&entry.workspace_id).bind(&entry.owner_user_id).bind(&entry.owner_agent_id)
                    .bind(entry.thread_id.as_str()).bind(entry.scope.as_str()).bind(chrono::Utc::now().timestamp()).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
                if count != 1 {
                    return Err(DatabaseError::InvalidInput(
                        "working monitor canonical snapshot changed".into(),
                    ));
                }
            }
        }
        let affected = if expected == 0 {
            let table = if activation {
                "memos_activation_monitor"
            } else {
                "memos_working_monitor"
            };
            sqlx::query(&format!("INSERT INTO {table}(workspace,user_id,cube_id,version,payload) VALUES(?,?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO NOTHING"))
                .bind(&access.workspace_id).bind(user).bind(cube).bind(next).bind(payload.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        } else {
            let table = if activation {
                "memos_activation_monitor"
            } else {
                "memos_working_monitor"
            };
            sqlx::query(&format!("UPDATE {table} SET version=?,payload=? WHERE workspace=? AND user_id=? AND cube_id=? AND version=?"))
                .bind(next).bind(payload.to_string()).bind(&access.workspace_id).bind(user).bind(cube).bind(expected).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        };
        if affected != 1 {
            return Err(DatabaseError::InvalidInput(
                "working monitor version conflict".into(),
            ));
        }
        for event in events {
            sqlx::query("INSERT INTO memos_event_logs(workspace,user_id,cube_id,event_id,payload) VALUES(?,?,?,?,?)")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(event["item_id"].as_str().unwrap()).bind(event.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(next as u64)
    }
    pub async fn append_query_monitor(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        items: &[Value],
        maxsize: u32,
    ) -> DatabaseResult<()> {
        authorize(access, user)?;
        for item in items {
            if item["user_id"].as_str() != Some(user)
                || item["mem_cube_id"].as_str() != Some(cube)
                || item["item_id"].as_str().is_none_or(str::is_empty)
                || item["query_text"].as_str().is_none_or(str::is_empty)
            {
                return Err(DatabaseError::InvalidInput(
                    "invalid query monitor identity".into(),
                ));
            }
            let time = item["timestamp"].as_str().ok_or_else(|| {
                DatabaseError::InvalidInput("invalid query monitor timestamp".into())
            })?;
            if chrono::DateTime::parse_from_rfc3339(time).is_err() {
                return Err(DatabaseError::InvalidInput(
                    "query monitor timestamp must be normalized".into(),
                ));
            }
            if !item["keywords"].is_null()
                && item["keywords"].as_array().is_none_or(|keys| {
                    keys.is_empty() || keys.len() > 1000 || keys.iter().any(|key| !key.is_string())
                })
            {
                return Err(DatabaseError::InvalidInput(
                    "invalid query monitor keywords".into(),
                ));
            }
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        let allowed:i64=sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes c JOIN memos_users u ON u.workspace=c.workspace AND u.user_id=? AND u.is_active=1 WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1 AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))")
            .bind(user).bind(&access.workspace_id).bind(cube).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if allowed == 0 {
            return Err(DatabaseError::InvalidInput(
                "query monitor cube access denied".into(),
            ));
        }
        for item in items {
            sqlx::query("INSERT INTO memos_query_monitor(workspace,user_id,cube_id,item_id,payload) VALUES(?,?,?,?,?) ON CONFLICT(workspace,user_id,cube_id,item_id) DO NOTHING")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(item["item_id"].as_str().unwrap()).bind(item.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            let stored:String=sqlx::query_scalar("SELECT payload FROM memos_query_monitor WHERE workspace=? AND user_id=? AND cube_id=? AND item_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(item["item_id"].as_str().unwrap()).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            if stored != item.to_string() {
                return Err(DatabaseError::InvalidInput(
                    "query monitor identity conflict".into(),
                ));
            }
        }
        if maxsize > 0 {
            sqlx::query("DELETE FROM memos_query_monitor WHERE workspace=? AND user_id=? AND cube_id=? AND sequence NOT IN (SELECT sequence FROM memos_query_monitor WHERE workspace=? AND user_id=? AND cube_id=? ORDER BY sequence DESC LIMIT ?)")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(&access.workspace_id).bind(user).bind(cube).bind(maxsize).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    pub async fn query_monitor_items(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
    ) -> DatabaseResult<Vec<Value>> {
        authorize(access, user)?;
        if !self.memos_cube_access(access, cube).await? {
            return Err(DatabaseError::InvalidInput(
                "query monitor cube access denied".into(),
            ));
        }
        let rows:Vec<String>=sqlx::query_scalar("SELECT payload FROM memos_query_monitor WHERE workspace=? AND user_id=? AND cube_id=? ORDER BY sequence")
            .bind(&access.workspace_id).bind(user).bind(cube).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        rows.into_iter()
            .map(|row| {
                serde_json::from_str(&row)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt query monitor item".into()))
            })
            .collect()
    }
    /// Task-scoped log receipt and events commit together; retries preserve the first log.
    pub async fn submit_scheduler_task_events(
        &self,
        access: &MemoryAccessContext,
        message: &Value,
        events: &[Value],
    ) -> DatabaseResult<()> {
        let user = message["user_id"]
            .as_str()
            .ok_or_else(|| DatabaseError::InvalidInput("missing log task user".into()))?;
        let cube = message["mem_cube_id"]
            .as_str()
            .ok_or_else(|| DatabaseError::InvalidInput("missing log task cube".into()))?;
        let id = message["item_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| DatabaseError::InvalidInput("missing log task id".into()))?;
        for event in events {
            if event["user_id"].as_str() != Some(user)
                || event["mem_cube_id"].as_str() != Some(cube)
                || event["item_id"].as_str().is_none_or(str::is_empty)
            {
                return Err(DatabaseError::InvalidInput(
                    "invalid scheduler event".into(),
                ));
            }
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let receipt:Option<String>=sqlx::query_scalar("SELECT payload FROM memos_task_log_receipts WHERE workspace=? AND user_id=? AND task_id=?").bind(&access.workspace_id).bind(user).bind(id).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if let Some(receipt) = receipt {
            if serde_json::from_str::<Value>(&receipt).ok().as_ref() != Some(message) {
                return Err(DatabaseError::InvalidInput(
                    "scheduler log task identity conflict".into(),
                ));
            }
            return tx.commit().await.map_err(DatabaseError::Sqlite);
        }
        for event in events {
            sqlx::query("INSERT INTO memos_event_logs(workspace,user_id,cube_id,event_id,payload) VALUES(?,?,?,?,?)").bind(&access.workspace_id).bind(user).bind(cube).bind(event["item_id"].as_str().unwrap()).bind(event.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        sqlx::query("INSERT INTO memos_task_log_receipts(workspace,user_id,task_id,payload) VALUES(?,?,?,?)").bind(&access.workspace_id).bind(user).bind(id).bind(message.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    pub async fn submit_memory_events(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        events: &[Value],
    ) -> DatabaseResult<()> {
        authorize(access, user)?;
        for event in events {
            if event["user_id"].as_str() != Some(user)
                || event["mem_cube_id"].as_str() != Some(cube)
                || event["item_id"].as_str().is_none_or(str::is_empty)
                || !event.is_object()
            {
                return Err(DatabaseError::InvalidInput(
                    "invalid memory event ownership or identity".into(),
                ));
            }
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        for event in events {
            sqlx::query("INSERT INTO memos_event_logs(workspace,user_id,cube_id,event_id,payload) VALUES(?,?,?,?,?) ON CONFLICT(workspace,user_id,event_id) DO NOTHING")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(event["item_id"].as_str().unwrap()).bind(event.to_string()).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            let existing:(String,String)=sqlx::query_as("SELECT cube_id,payload FROM memos_event_logs WHERE workspace=? AND user_id=? AND event_id=?")
                .bind(&access.workspace_id).bind(user).bind(event["item_id"].as_str().unwrap()).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            if existing.0 != cube || existing.1 != event.to_string() {
                return Err(DatabaseError::InvalidInput(
                    "memory event identity reused with different content".into(),
                ));
            }
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    pub async fn memory_events(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        after: i64,
        limit: u32,
    ) -> DatabaseResult<Vec<(i64, Value)>> {
        authorize(access, user)?;
        if limit == 0 || limit > 1000 || after < 0 {
            return Err(DatabaseError::InvalidInput(
                "invalid memory event page".into(),
            ));
        }
        let rows:Vec<(i64,String)>=sqlx::query_as("SELECT sequence,payload FROM memos_event_logs WHERE workspace=? AND user_id=? AND cube_id=? AND sequence>? ORDER BY sequence LIMIT ?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(after).bind(limit).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        rows.into_iter()
            .map(|(sequence, payload)| {
                serde_json::from_str(&payload)
                    .map(|value| (sequence, value))
                    .map_err(|_| DatabaseError::InvalidInput("corrupt memory event".into()))
            })
            .collect()
    }
    async fn change_task_status(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        task: &str,
        patch: Value,
        replace: bool,
        only_existing: bool,
        now: i64,
    ) -> DatabaseResult<()> {
        authorize(access, user)?;
        if task.is_empty() {
            return Err(DatabaseError::InvalidInput("task ID is empty".into()));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::change_task_status_in_transaction(
            &mut tx,
            access,
            user,
            task,
            patch,
            replace,
            only_existing,
            now,
        )
        .await?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    pub(crate) async fn change_task_status_in_transaction(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        access: &MemoryAccessContext,
        user: &str,
        task: &str,
        patch: Value,
        replace: bool,
        only_existing: bool,
        now: i64,
    ) -> DatabaseResult<()> {
        // Expiry applies to the whole user hash, matching upstream Redis HSET/EXPIRE.
        sqlx::query("DELETE FROM memos_task_status WHERE workspace=? AND user_id=? AND EXISTS(SELECT 1 FROM memos_task_user_expiry WHERE workspace=? AND user_id=? AND expires_at<=?)")
            .bind(&access.workspace_id).bind(user).bind(&access.workspace_id).bind(user).bind(now).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        if let Some(next) = patch.get("status").and_then(Value::as_str) {
            let current: Option<Option<String>> = sqlx::query_scalar(
                "SELECT json_extract(payload,'$.status') FROM memos_task_status WHERE workspace=? AND user_id=? AND task_id=?",
            )
            .bind(&access.workspace_id)
            .bind(user)
            .bind(task)
            .fetch_optional(&mut **tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
            let from = current.flatten();
            if !is_valid_task_transition(from.as_deref(), next) {
                return Err(DatabaseError::InvalidInput(format!(
                    "illegal task status transition: {} -> {}",
                    from.as_deref().unwrap_or("none"),
                    next
                )));
            }
        }
        let affected = if only_existing {
            sqlx::query("UPDATE memos_task_status SET payload=json_patch(payload,?) WHERE workspace=? AND user_id=? AND task_id=?")
                .bind(patch.to_string()).bind(&access.workspace_id).bind(user).bind(task).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        } else {
            sqlx::query("INSERT INTO memos_task_status(workspace,user_id,task_id,payload) VALUES(?,?,?,?) ON CONFLICT(workspace,user_id,task_id) DO UPDATE SET payload=CASE WHEN ? THEN excluded.payload ELSE json_patch(payload,excluded.payload) END")
                .bind(&access.workspace_id).bind(user).bind(task).bind(patch.to_string()).bind(replace).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        };
        if affected > 0 {
            // The user's TTL is set when the hash is created (or re-created after it
            // expired). Later writes to a live hash do not extend it.
            sqlx::query("INSERT INTO memos_task_user_expiry(workspace,user_id,expires_at) VALUES(?,?,?) ON CONFLICT(workspace,user_id) DO UPDATE SET expires_at=excluded.expires_at WHERE memos_task_user_expiry.expires_at<=?")
                .bind(&access.workspace_id).bind(user).bind(now.saturating_add(604800)).bind(now).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        }
        if replace && let Some(business) = patch.get("business_task_id").and_then(Value::as_str) {
            sqlx::query("DELETE FROM memos_business_items WHERE workspace=? AND user_id=? AND business_id=? AND expires_at<=?")
                .bind(&access.workspace_id).bind(user).bind(business).bind(now).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("INSERT INTO memos_business_items(workspace,user_id,business_id,task_id,expires_at) VALUES(?,?,?,?,?) ON CONFLICT(workspace,user_id,business_id,task_id) DO UPDATE SET expires_at=excluded.expires_at")
                .bind(&access.workspace_id).bind(user).bind(business).bind(task).bind(now.saturating_add(604800)).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
            // Redis expires the entire business-task set, not only its newest member.
            sqlx::query("UPDATE memos_business_items SET expires_at=? WHERE workspace=? AND user_id=? AND business_id=?")
                .bind(now.saturating_add(604800)).bind(&access.workspace_id).bind(user).bind(business).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        }
        Ok(())
    }
    pub async fn task_submitted(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        task: &str,
        kind: &str,
        cube: &str,
        business: Option<&str>,
        now: i64,
    ) -> DatabaseResult<()> {
        let mut payload = json!({"status":"waiting","task_type":kind,"mem_cube_id":cube,"submitted_at":timestamp(now)?});
        if let Some(business) = business.filter(|id| !id.is_empty()) {
            payload["business_task_id"] = json!(business);
        }
        self.change_task_status(access, user, task, payload, true, false, now)
            .await
    }
    pub async fn task_started(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        task: &str,
        now: i64,
    ) -> DatabaseResult<()> {
        self.change_task_status(
            access,
            user,
            task,
            json!({"status":"in_progress","started_at":timestamp(now)?}),
            false,
            false,
            now,
        )
        .await
    }
    pub async fn task_completed(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        task: &str,
        now: i64,
    ) -> DatabaseResult<()> {
        self.change_task_status(
            access,
            user,
            task,
            json!({"status":"completed","completed_at":timestamp(now)?}),
            false,
            true,
            now,
        )
        .await
    }
    pub async fn task_failed(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        task: &str,
        error: &str,
        now: i64,
    ) -> DatabaseResult<()> {
        self.change_task_status(
            access,
            user,
            task,
            json!({"status":"failed","error":error,"failed_at":timestamp(now)?}),
            false,
            false,
            now,
        )
        .await
    }
    pub async fn tasks_for_user(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        now: i64,
    ) -> DatabaseResult<std::collections::BTreeMap<String, Value>> {
        authorize(access, user)?;
        let rows:Vec<(String,String)>=sqlx::query_as("SELECT task_id,payload FROM memos_task_status WHERE workspace=? AND user_id=? AND EXISTS(SELECT 1 FROM memos_task_user_expiry WHERE workspace=? AND user_id=? AND expires_at>?) ORDER BY task_id")
            .bind(&access.workspace_id).bind(user).bind(&access.workspace_id).bind(user).bind(now).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        rows.into_iter()
            .map(|(id, payload)| {
                serde_json::from_str(&payload)
                    .map(|value| (id, value))
                    .map_err(|_| DatabaseError::InvalidInput("corrupt task status".into()))
            })
            .collect()
    }
    pub async fn task_status(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        task: &str,
        now: i64,
    ) -> DatabaseResult<Option<Value>> {
        Ok(self.tasks_for_user(access, user, now).await?.remove(task))
    }
    /// Authorize an external scheduler transport against the same live Cube
    /// policy as the SQLite queue, without reading or changing task state.
    pub async fn authorize_scheduler_scope(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
    ) -> DatabaseResult<()> {
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }

    /// Read tracker rows and durable queue leases under one authorized snapshot.
    pub async fn scheduler_scope_snapshot(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cubes: &[String],
        now: i64,
    ) -> DatabaseResult<Value> {
        if cubes.is_empty() || cubes.len() > 1000 {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler cube scope".into(),
            ));
        }
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        for cube in cubes {
            Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        }
        let cubes = serde_json::to_string(cubes)
            .map_err(|_| DatabaseError::InvalidInput("invalid scheduler cube scope".into()))?;
        let rows: Vec<(String,String)> = sqlx::query_as("SELECT task_id,payload FROM memos_task_status WHERE workspace=? AND user_id=? AND json_extract(payload,'$.mem_cube_id') IN (SELECT value FROM json_each(?)) AND EXISTS(SELECT 1 FROM memos_task_user_expiry WHERE workspace=? AND user_id=? AND expires_at>?) ORDER BY task_id")
            .bind(&access.workspace_id).bind(user).bind(&cubes).bind(&access.workspace_id).bind(user).bind(now)
            .fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut tasks = serde_json::Map::new();
        for (id, payload) in rows {
            tasks.insert(
                id,
                serde_json::from_str::<Value>(&payload)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt task status".into()))?,
            );
        }
        let pending: Vec<(String,String,String,Option<String>,i64)> = sqlx::query_as("SELECT task_id,cube_id,payload,lease_token,lease_until FROM memos_pending_tasks WHERE workspace=? AND user_id=? AND cube_id IN (SELECT value FROM json_each(?)) ORDER BY sequence")
            .bind(&access.workspace_id).bind(user).bind(&cubes)
            .fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut queue = Vec::with_capacity(pending.len());
        for (task_id, cube, payload, token, lease_until) in pending {
            let payload: Value = serde_json::from_str(&payload).map_err(|_| {
                DatabaseError::InvalidInput("corrupt scheduler queue payload".into())
            })?;
            queue.push(json!({"task_id":task_id,"cube_id":cube,"payload":payload,
                "in_progress":token.is_some() && lease_until>now,"lease_until":lease_until}));
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(json!({"tasks":tasks,"queue":queue}))
    }
    /// Scheduler reads re-check active user/cube ACL in the same snapshot as status rows.
    pub async fn scheduler_task_statuses(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        ids: &[String],
        now: i64,
    ) -> DatabaseResult<Vec<Option<Value>>> {
        if ids.is_empty() || ids.len() > 1000 || ids.iter().any(|id| id.trim().is_empty()) {
            return Err(DatabaseError::InvalidInput(
                "invalid scheduler status batch".into(),
            ));
        }
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let requested = serde_json::to_string(ids)
            .map_err(|_| DatabaseError::InvalidInput("invalid scheduler status IDs".into()))?;
        let rows:Vec<(Option<String>,)>=sqlx::query_as("SELECT task.payload FROM json_each(?) AS requested LEFT JOIN memos_task_status AS task ON task.workspace=? AND task.user_id=? AND task.task_id=requested.value AND EXISTS(SELECT 1 FROM memos_task_user_expiry WHERE workspace=? AND user_id=? AND expires_at>?) ORDER BY CAST(requested.key AS INTEGER)")
            .bind(requested).bind(&access.workspace_id).bind(user).bind(&access.workspace_id).bind(user).bind(now).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut result = Vec::with_capacity(rows.len());
        for (payload,) in rows {
            let value = payload
                .map(|payload| {
                    serde_json::from_str::<Value>(&payload)
                        .map_err(|_| DatabaseError::InvalidInput("corrupt task status".into()))
                })
                .transpose()?;
            if value
                .as_ref()
                .is_some_and(|value| value["mem_cube_id"].as_str() != Some(cube))
            {
                return Err(DatabaseError::InvalidInput(
                    "scheduler task cube mismatch".into(),
                ));
            }
            result.push(value);
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(result)
    }
    /// Administrator-only equivalent of upstream global tracking, scoped to this workspace.
    pub async fn tasks_for_workspace(
        &self,
        access: &MemoryAccessContext,
        now: i64,
    ) -> DatabaseResult<std::collections::BTreeMap<String, std::collections::BTreeMap<String, Value>>>
    {
        if !access.system {
            return Err(DatabaseError::InvalidInput(
                "global task status requires system access".into(),
            ));
        }
        let users:Vec<(String,)>=sqlx::query_as("SELECT user_id FROM memos_task_user_expiry WHERE workspace=? AND expires_at>? ORDER BY user_id")
            .bind(&access.workspace_id).bind(now).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        let mut result = std::collections::BTreeMap::new();
        for (user,) in users {
            let tasks = self.tasks_for_user(access, &user, now).await?;
            if !tasks.is_empty() {
                result.insert(user, tasks);
            }
        }
        Ok(result)
    }
    /// Aggregate only the requested Cube's business items, checking its live ACL
    /// in the same transaction as tracker and expiry reads.
    pub async fn cube_business_task_status(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        business: &str,
        now: i64,
    ) -> DatabaseResult<Option<Value>> {
        if business.trim().is_empty() {
            return Err(DatabaseError::InvalidInput(
                "empty business task identifier".into(),
            ));
        }
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let rows: Vec<String> = sqlx::query_scalar("SELECT t.payload FROM memos_business_items b
            JOIN memos_task_status t ON t.workspace=b.workspace AND t.user_id=b.user_id AND t.task_id=b.task_id
            WHERE b.workspace=? AND b.user_id=? AND b.business_id=? AND b.expires_at>?
            AND json_extract(t.payload,'$.mem_cube_id')=?
            AND EXISTS(SELECT 1 FROM memos_task_user_expiry e WHERE e.workspace=b.workspace AND e.user_id=b.user_id AND e.expires_at>?)
            ORDER BY b.task_id")
            .bind(&access.workspace_id).bind(user).bind(business).bind(now).bind(cube).bind(now)
            .fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let tasks: Vec<Value> = rows
            .into_iter()
            .map(|row| {
                serde_json::from_str(&row)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt business task status".into()))
            })
            .collect::<DatabaseResult<_>>()?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        if tasks.is_empty() {
            return Ok(None);
        }
        let statuses: Vec<&str> = tasks
            .iter()
            .filter_map(|task| task["status"].as_str())
            .collect();
        let status = if statuses.contains(&"failed") {
            "failed"
        } else if statuses
            .iter()
            .any(|status| matches!(*status, "waiting" | "in_progress"))
        {
            "in_progress"
        } else if statuses.len() == tasks.len()
            && statuses.iter().all(|status| *status == "completed")
        {
            "completed"
        } else if statuses.len() == tasks.len()
            && statuses
                .iter()
                .all(|status| matches!(*status, "completed" | "cancelled"))
        {
            "cancelled"
        } else {
            "unknown"
        };
        let errors: Vec<&Value> = tasks
            .iter()
            .filter(|task| task["status"] == "failed")
            .filter_map(|task| task.get("error"))
            .collect();
        Ok(Some(
            json!({"status":status,"business_task_id":business,"item_count":tasks.len(),
            "item_statuses":statuses,"errors":errors}),
        ))
    }
    pub async fn business_task_status(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        business: &str,
        now: i64,
    ) -> DatabaseResult<Option<Value>> {
        let tasks = self.tasks_for_user(access, user, now).await?;
        let ids:Vec<(String,)>=sqlx::query_as("SELECT task_id FROM memos_business_items WHERE workspace=? AND user_id=? AND business_id=? AND expires_at>? ORDER BY task_id")
            .bind(&access.workspace_id).bind(user).bind(business).bind(now).fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        let statuses: Vec<_> = ids
            .iter()
            .filter_map(|(id,)| tasks.get(id))
            .filter_map(|task| task["status"].as_str())
            .collect();
        if statuses.is_empty() {
            return Ok(None);
        }
        let status = if statuses.contains(&"failed") {
            "failed"
        } else if statuses
            .iter()
            .any(|s| matches!(*s, "waiting" | "in_progress"))
        {
            "in_progress"
        } else if statuses.iter().all(|s| *s == "completed") {
            "completed"
        } else if statuses
            .iter()
            .all(|s| matches!(*s, "completed" | "cancelled"))
        {
            "cancelled"
        } else {
            "unknown"
        };
        let errors: Vec<_> = ids
            .iter()
            .filter_map(|(id,)| tasks.get(id))
            .filter(|task| task["status"] == "failed")
            .filter_map(|task| task.get("error"))
            .cloned()
            .collect();
        Ok(Some(
            json!({"status":status,"business_task_id":business,"item_count":ids.len(),"item_statuses":statuses,"errors":errors}),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use poem_protocol::SessionId;

    #[test]
    fn task_transition_table_allows_lifecycle_and_rejects_reopening_terminal_states() {
        // Fresh task and normal lifecycle.
        assert!(is_valid_task_transition(None, "waiting"));
        assert!(is_valid_task_transition(Some("waiting"), "in_progress"));
        assert!(is_valid_task_transition(Some("in_progress"), "completed"));
        assert!(is_valid_task_transition(Some("in_progress"), "failed"));
        assert!(is_valid_task_transition(Some("failed"), "waiting"));
        // A retried task may complete without passing through in_progress.
        assert!(is_valid_task_transition(Some("failed"), "completed"));
        // Cancellation is reachable from any live state.
        assert!(is_valid_task_transition(Some("waiting"), "cancelled"));
        assert!(is_valid_task_transition(Some("in_progress"), "cancelled"));
        // Idempotent re-assertion of the same status.
        assert!(is_valid_task_transition(Some("completed"), "completed"));
        assert!(is_valid_task_transition(Some("cancelled"), "cancelled"));
        // Terminal states cannot be reopened or overwritten by a late worker.
        assert!(!is_valid_task_transition(Some("completed"), "in_progress"));
        assert!(!is_valid_task_transition(Some("completed"), "failed"));
        assert!(!is_valid_task_transition(Some("cancelled"), "completed"));
        assert!(!is_valid_task_transition(Some("cancelled"), "waiting"));
        // Unknown source status is rejected.
        assert!(!is_valid_task_transition(Some("bogus"), "waiting"));
    }

    #[tokio::test]
    async fn user_task_hash_ttl_is_not_refreshed_by_later_writes() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("ttl.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("ttl").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        // Created at t=100, so the hash expires at t=100+604800.
        store
            .task_submitted(&access, "root", "a", "add", "cube", None, 100)
            .await
            .unwrap();
        // A later write well inside the window must not push the expiry out.
        store
            .task_submitted(&access, "root", "b", "add", "cube", None, 600_000)
            .await
            .unwrap();
        let expires_at = 100 + 604_800;
        assert!(
            store
                .tasks_for_user(&access, "root", expires_at - 1)
                .await
                .unwrap()
                .contains_key("a")
        );
        assert!(
            store
                .tasks_for_user(&access, "root", expires_at)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn illegal_task_status_transition_is_rejected_and_keeps_stored_status() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("transition.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("transition").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        let now = chrono::Utc::now().timestamp();
        store
            .change_task_status(
                &access,
                "root",
                "t1",
                json!({"status":"cancelled","task_type":"mem_update","mem_cube_id":"cube"}),
                true,
                false,
                now,
            )
            .await
            .unwrap();
        let reopened = store
            .change_task_status(
                &access,
                "root",
                "t1",
                json!({"status":"in_progress"}),
                false,
                false,
                now,
            )
            .await;
        assert!(reopened.is_err());
        let status = store
            .task_status(&access, "root", "t1", now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status["status"], "cancelled");
    }

    #[test]
    fn retry_backoff_is_bounded_and_preserves_first_attempt_delay() {
        assert_eq!(retry_backoff_delay(5, 0), 5);
        assert_eq!(retry_backoff_delay(5, 1), 10);
        assert_eq!(retry_backoff_delay(5, 2), 20);
        assert_eq!(retry_backoff_delay(100_000, 20), 86_400);
        assert_eq!(retry_backoff_delay(0, 99), 0);
    }

    #[tokio::test]
    async fn scheduler_batch_enqueue_conflict_rolls_back_tasks_and_statuses() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("enqueue-batch.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("batch-enqueue").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let task = |id: &str, text: &str| json!({"user_id":"root","mem_cube_id":"cube","item_id":id,"label":"mem_update","content":text,"task_id":"business"});
        store
            .enqueue_scheduler_task(&access, &task("existing", "original"))
            .await
            .unwrap();
        assert!(
            store
                .enqueue_scheduler_tasks(
                    &access,
                    &[task("new", "new"), task("existing", "changed")]
                )
                .await
                .is_err()
        );
        let now = chrono::Utc::now().timestamp();
        assert!(
            store
                .task_status(&access, "root", "new", now)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .business_task_status(&access, "root", "business", now)
                .await
                .unwrap()
                .unwrap()["item_count"],
            1
        );
        store
            .enqueue_scheduler_tasks(&access, &[task("new", "new"), task("existing", "original")])
            .await
            .unwrap();
        assert_eq!(
            store
                .business_task_status(&access, "root", "business", now)
                .await
                .unwrap()
                .unwrap()["item_count"],
            2
        );
        assert_eq!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "owner", now, 30, 10)
                .await
                .unwrap()
                .len(),
            2
        );
    }
    #[tokio::test]
    async fn scheduler_status_snapshot_denies_deleted_cube() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("status-acl.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("status-acl").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        store.enqueue_scheduler_task(&access,&json!({"user_id":"root","mem_cube_id":"cube","item_id":"task","label":"answer","content":"tea"})).await.unwrap();
        let now = chrono::Utc::now().timestamp();
        let snapshot = store
            .scheduler_task_statuses(
                &access,
                "root",
                "cube",
                &["task".into(), "missing".into(), "task".into()],
                now,
            )
            .await
            .unwrap();
        assert_eq!(snapshot.len(), 3);
        assert_eq!(snapshot[0].as_ref().unwrap()["status"], "waiting");
        assert!(snapshot[1].is_none());
        assert_eq!(snapshot[0], snapshot[2]);
        assert!(store.delete_memos_cube(&access, "cube").await.unwrap());
        assert!(
            store
                .task_status(&access, "root", "task", now)
                .await
                .unwrap()
                .is_some(),
            "revocation must not destroy durable task history"
        );
        assert!(
            store
                .scheduler_task_statuses(&access, "root", "cube", &["task".into()], now)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn scheduler_rejects_invalid_optional_fields_before_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("payload-shapes.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("payload-shapes").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let base = json!({"user_id":"root","mem_cube_id":"cube","item_id":"task","label":"answer","content":"tea"});
        for (field, value) in [
            ("timestamp", json!("invalid")),
            ("session_id", json!(17)),
            ("chat_history", json!({})),
            ("info", json!([])),
            ("task_id", json!(false)),
            ("label", json!(" ")),
            ("user_context", json!({"user_id":7})),
            ("user_context", json!({"operation":{}})),
            (
                "user_context",
                json!({"operation":[{"permissions":["admin"]}]}),
            ),
            (
                "user_context",
                json!({"operation":[{"permissions":"read"}]}),
            ),
            ("user_context", json!({"operation":[false]})),
        ] {
            let mut payload = base.clone();
            payload[field] = value;
            assert!(
                store
                    .enqueue_scheduler_task(&access, &payload)
                    .await
                    .is_err()
            );
        }
        assert!(
            store
                .task_status(&access, "root", "task", chrono::Utc::now().timestamp())
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .claim_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    "token",
                    chrono::Utc::now().timestamp(),
                    30,
                    10
                )
                .await
                .unwrap()
                .is_empty()
        );
        let mut valid = base;
        valid["user_context"] = json!({"project_id":"project","custom":{"keep":true},"operation":[{"mem_cube_id":"cube","permissions":["read","write","delete","execute"]}]});
        store.enqueue_scheduler_task(&access, &valid).await.unwrap();
        let claimed = store
            .claim_scheduler_tasks(
                &access,
                "root",
                "cube",
                "token",
                chrono::Utc::now().timestamp(),
                30,
                10,
            )
            .await
            .unwrap();
        assert_eq!(claimed[0], valid);
    }
    #[tokio::test]
    async fn memory_store_initializes_nested_recovery_directory_and_reports_path_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new").join("cache").join("memory.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert!(path.is_file());
        let session = SessionId::new("fresh").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        assert!(
            store
                .claim_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    "owner",
                    chrono::Utc::now().timestamp(),
                    30,
                    10
                )
                .await
                .unwrap()
                .is_empty()
        );
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, "file").unwrap();
        assert!(matches!(
            SqliteMemoryStore::new(blocked.join("memory.sqlite")).await,
            Err(DatabaseError::Io(_))
        ));
    }
    #[tokio::test]
    async fn registered_label_claim_leaves_disabled_tasks_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("labels.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("labels").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        for label in ["mem_update", "answer"] {
            store.enqueue_scheduler_task(&access,&json!({"user_id":"root","mem_cube_id":"cube","item_id":label,"label":label,"content":"work"})).await.unwrap();
        }
        let now = chrono::Utc::now().timestamp();
        let rows = store
            .claim_scheduler_tasks_for_labels(
                &access,
                "root",
                "cube",
                "owner",
                now,
                30,
                10,
                Some(&["answer".into()]),
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["label"], "answer");
        assert_eq!(
            store
                .task_status(&access, "root", "mem_update", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "waiting"
        );
        assert!(
            store
                .claim_scheduler_tasks_for_labels(
                    &access,
                    "root",
                    "cube",
                    "none",
                    now,
                    30,
                    10,
                    Some(&[])
                )
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .claim_scheduler_tasks_for_labels(
                    &access,
                    "root",
                    "cube",
                    "enabled",
                    now,
                    30,
                    10,
                    Some(&["mem_update".into()])
                )
                .await
                .unwrap()
                .len(),
            1
        );
    }
    #[tokio::test]
    async fn priority_claim_respects_filter_fifo_leases_and_validates_policy() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("priority.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("priority").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let special = "quoted.'label";
        for (id, label) in [
            ("background", "background"),
            ("answer", "answer"),
            ("query-one", "query"),
            ("query-two", "query"),
            ("special", special),
        ] {
            store.enqueue_scheduler_task(&access,&json!({"user_id":"root","mem_cube_id":"cube","item_id":id,"label":label,"content":"work"})).await.unwrap();
        }
        let policy = std::collections::BTreeMap::from([
            ("query".into(), 1),
            ("answer".into(), 2),
            (special.into(), 1),
        ]);
        let invalid = std::collections::BTreeMap::from([("query".into(), 0)]);
        assert!(
            store
                .claim_scheduler_tasks_with_priorities(
                    &access,
                    "root",
                    "cube",
                    "bad",
                    10,
                    30,
                    1,
                    None,
                    Some(&invalid)
                )
                .await
                .is_err()
        );
        assert!(
            store
                .claim_scheduler_tasks_with_priorities(
                    &access,
                    "foreign",
                    "cube",
                    "bad",
                    10,
                    30,
                    1,
                    None,
                    Some(&policy)
                )
                .await
                .is_err()
        );
        let first = store
            .claim_scheduler_tasks_with_priorities(
                &access,
                "root",
                "cube",
                "first",
                10,
                30,
                1,
                None,
                Some(&policy),
            )
            .await
            .unwrap();
        assert_eq!(first[0]["item_id"], "query-one");
        let labels = vec!["answer".into(), "background".into()];
        let filtered = store
            .claim_scheduler_tasks_with_priorities(
                &access,
                "root",
                "cube",
                "second",
                11,
                30,
                1,
                Some(&labels),
                Some(&policy),
            )
            .await
            .unwrap();
        assert_eq!(filtered[0]["item_id"], "answer");
        let rest = store
            .claim_scheduler_tasks_with_priorities(
                &access,
                "root",
                "cube",
                "third",
                12,
                30,
                10,
                None,
                Some(&policy),
            )
            .await
            .unwrap();
        assert_eq!(
            rest.iter()
                .map(|task| task["item_id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["query-two", "special", "background"]
        );
        assert!(
            store
                .claim_scheduler_tasks_with_priorities(
                    &access,
                    "root",
                    "cube",
                    "none",
                    13,
                    30,
                    10,
                    None,
                    Some(&policy)
                )
                .await
                .unwrap()
                .is_empty()
        );
    }
    #[tokio::test]
    async fn corrupt_pending_identity_rolls_back_prior_batch_claims() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("corrupt.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("corrupt").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        for id in ["one", "two"] {
            store.enqueue_scheduler_task(&access,&json!({"user_id":"root","mem_cube_id":"cube","item_id":id,"label":"add","content":"work"})).await.unwrap();
        }
        sqlx::query("UPDATE memos_pending_tasks SET payload=json_set(payload,'$.item_id','other') WHERE task_id='two'").execute(&store.pool).await.unwrap();
        let now = chrono::Utc::now().timestamp();
        assert!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "owner", now, 30, 10)
                .await
                .is_err()
        );
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM memos_pending_tasks WHERE lease_token IS NOT NULL",
        )
        .fetch_one(&store.pool)
        .await
        .unwrap();
        assert_eq!(count, 0);
        assert_eq!(
            store
                .task_status(&access, "root", "one", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "waiting"
        );
        assert!(
            store
                .task_status(&access, "root", "other", now)
                .await
                .unwrap()
                .is_none()
        );
        sqlx::query("UPDATE memos_pending_tasks SET payload=json_set(payload,'$.item_id','two','$.user_id','stranger') WHERE task_id='two'").execute(&store.pool).await.unwrap();
        assert!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "owner", now, 30, 10)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn scheduler_log_receipt_is_atomic_and_retries_do_not_duplicate_events() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("receipt.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("receipt").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let task = json!({"user_id":"root","mem_cube_id":"cube","item_id":"task","content":"work"});
        let event = json!({"user_id":"root","mem_cube_id":"cube","item_id":"event"});
        assert!(
            store
                .submit_scheduler_task_events(&access, &task, &[event.clone(), event.clone()])
                .await
                .is_err()
        );
        assert!(
            store
                .memory_events(&access, "root", "cube", 0, 10)
                .await
                .unwrap()
                .is_empty()
        );
        store
            .submit_scheduler_task_events(&access, &task, &[event.clone()])
            .await
            .unwrap();
        let mut retry_event = event;
        retry_event["item_id"] = json!("retry-event");
        store
            .submit_scheduler_task_events(&access, &task, &[retry_event])
            .await
            .unwrap();
        assert_eq!(
            store
                .memory_events(&access, "root", "cube", 0, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        let mut conflict = task;
        conflict["content"] = json!("other");
        assert!(
            store
                .submit_scheduler_task_events(&access, &conflict, &[])
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn scheduler_failure_releases_lease_and_delays_retry() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("failure.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("failure").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let task = json!({"user_id":"root","mem_cube_id":"cube","item_id":"one","label":"add","content":"work"});
        store.enqueue_scheduler_task(&access, &task).await.unwrap();
        store
            .claim_scheduler_tasks(&access, "root", "cube", "old", 10, 20, 1)
            .await
            .unwrap();
        assert!(
            !store
                .fail_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into(), "missing".into()],
                    "old",
                    "failed",
                    11,
                    5
                )
                .await
                .unwrap()
        );
        assert!(
            store
                .renew_scheduler_task(&access, "root", "cube", "one", "old", 11, 20)
                .await
                .unwrap()
        );
        assert!(
            store
                .fail_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into()],
                    "old",
                    "failed",
                    12,
                    5
                )
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .task_status(&access, "root", "one", 12)
                .await
                .unwrap()
                .unwrap()["status"],
            "failed"
        );
        assert!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "new", 16, 20, 1)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "new", 17, 20, 1)
                .await
                .unwrap(),
            vec![task]
        );
        assert!(
            !store
                .fail_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into()],
                    "old",
                    "stale",
                    18,
                    5
                )
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .task_status(&access, "root", "one", 18)
                .await
                .unwrap()
                .unwrap()["status"],
            "in_progress"
        );
    }
    #[tokio::test]
    async fn scheduler_claim_and_completion_roll_back_status_failures() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("lifecycle.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("lifecycle").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let payload = json!({"user_id":"root","mem_cube_id":"cube","item_id":"one","label":"add","content":"work"});
        store
            .enqueue_scheduler_task(&access, &payload)
            .await
            .unwrap();
        let now = chrono::Utc::now().timestamp();
        sqlx::query("CREATE TRIGGER fail_status_update BEFORE UPDATE ON memos_task_status BEGIN SELECT RAISE(ABORT,'injected failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "owner", now, 60, 10)
                .await
                .is_err()
        );
        let token: Option<String> =
            sqlx::query_scalar("SELECT lease_token FROM memos_pending_tasks")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert!(token.is_none());
        sqlx::query("DROP TRIGGER fail_status_update")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .claim_scheduler_tasks(&access, "root", "cube", "owner", now, 60, 10)
            .await
            .unwrap();
        assert_eq!(
            store
                .task_status(&access, "root", "one", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "in_progress"
        );
        sqlx::query("CREATE TRIGGER fail_status_update BEFORE UPDATE ON memos_task_status BEGIN SELECT RAISE(ABORT,'injected failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .acknowledge_scheduler_tasks(&access, "root", "cube", &["one".into()], "owner", now)
                .await
                .is_err()
        );
        assert!(
            store
                .renew_scheduler_task(&access, "root", "cube", "one", "owner", now, 60)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .task_status(&access, "root", "one", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "in_progress"
        );
        sqlx::query("DROP TRIGGER fail_status_update")
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .acknowledge_scheduler_tasks(&access, "root", "cube", &["one".into()], "owner", now)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .task_status(&access, "root", "one", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "completed"
        );
    }
    #[tokio::test]
    async fn polardb_preparation_survives_reopen_and_publishes_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prepared.sqlite");
        let store = SqliteMemoryStore::new(path.clone()).await.unwrap();
        let session = SessionId::new("prepare").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let proposal = |prefix: &str| -> Vec<Value> {
            ["LongTermMemory", "UserMemory"].iter().enumerate().map(|(i, kind)| json!({
                "item_id":format!("{prefix}-{i}"),"user_id":"root","mem_cube_id":"cube","session_id":"prepare","label":"polardb_optimize",
                "content":json!({"cube_id":"target","slot":"text","memory_type":kind,"target_binding":"a".repeat(64),"candidate_limit":10000}).to_string()
            })).collect()
        };
        let first = proposal("first");
        assert_eq!(
            store
                .prepare_due_polardb_optimization(&access, "cube", 100, 100, &first)
                .await
                .unwrap(),
            Some(first.clone())
        );
        for table in ["memos_pending_tasks", "memos_optimizer_clock"] {
            let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                .fetch_one(&store.pool)
                .await
                .unwrap();
            assert_eq!(count, 0);
        }
        // An old scheduler API cannot steal the reserved scheduling slot.
        assert!(
            !store
                .enqueue_due_structure_optimization(&access, "cube", 100, 100, &proposal("loser"))
                .await
                .unwrap()
        );
        drop(store);
        let store = SqliteMemoryStore::new(path).await.unwrap();
        assert!(
            store
                .structure_optimization_due(&access, "cube", 101, 100)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .prepare_due_polardb_optimization(&access, "cube", 101, 100, &proposal("loser"))
                .await
                .unwrap(),
            Some(first.clone())
        );
        assert!(
            store
                .commit_prepared_polardb_optimization(&access, "cube", 101, &proposal("loser"))
                .await
                .is_err()
        );
        let foreign =
            MemoryAccessContext::for_session("workspace", &session, Some("other".into()), None);
        assert!(
            store
                .commit_prepared_polardb_optimization(&foreign, "cube", 101, &first)
                .await
                .is_err()
        );
        // A late memory notification must survive publication of an older plan.
        store
            .request_structure_optimization(&access, "cube")
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER fail_prepared_second BEFORE INSERT ON memos_pending_tasks WHEN NEW.task_id='first-1' BEGIN SELECT RAISE(ABORT,'injected'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .commit_prepared_polardb_optimization(&access, "cube", 102, &first)
                .await
                .is_err()
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_pending_tasks")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        assert_eq!(
            store
                .prepare_due_polardb_optimization(&access, "cube", 102, 100, &proposal("retry"))
                .await
                .unwrap(),
            Some(first.clone())
        );
        sqlx::query("DROP TRIGGER fail_prepared_second")
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .commit_prepared_polardb_optimization(&access, "cube", 102, &first)
                .await
                .unwrap()
        );
        assert!(
            !store
                .commit_prepared_polardb_optimization(&access, "cube", 102, &first)
                .await
                .unwrap()
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_optimizer_preparations")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        let clock: i64 = sqlx::query_scalar("SELECT last_enqueued FROM memos_optimizer_clock")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(clock, -86400);
        assert!(
            !store
                .structure_optimization_due(&access, "cube", 102, 100)
                .await
                .unwrap()
        );
        let pending = store
            .claim_scheduler_tasks(&access, "root", "cube", "lease", 102, 30, 10)
            .await
            .unwrap();
        assert_eq!(pending, first);
    }
    #[tokio::test]
    async fn cube_optimizer_batches_bind_pairs_and_rollback_all_targets() {
        for label in ["postgres_optimize", "polardb_optimize"] {
            let dir = tempfile::tempdir().unwrap();
            let store = SqliteMemoryStore::new(dir.path().join("postgres-periodic.sqlite"))
                .await
                .unwrap();
            let session = SessionId::new("periodic").unwrap();
            let access =
                MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
            store.ensure_memos_identity(&access).await.unwrap();
            store
                .create_memos_cube(&access, "cube", "Cube", None)
                .await
                .unwrap();
            let mut tasks = Vec::new();
            for target in ["a", "b"] {
                for (index, scope) in ["LongTermMemory", "UserMemory"].iter().enumerate() {
                    tasks.push(json!({"user_id":"root","mem_cube_id":"cube","item_id":format!("{target}-{index}"),"label":label,
                    "content":json!({"cube_id":target,"slot":"text","memory_type":scope,"target_binding":"a".repeat(64),"candidate_limit":10000}).to_string()}));
                }
            }
            let mut mismatched = tasks.clone();
            let mut mixed = tasks.clone();
            mixed[1]["label"] = json!(if label == "postgres_optimize" {
                "polardb_optimize"
            } else {
                "postgres_optimize"
            });
            assert!(
                store
                    .enqueue_due_structure_optimization(&access, "cube", 100, 100, &mixed)
                    .await
                    .is_err()
            );
            let mut payload: Value =
                serde_json::from_str(mismatched[1]["content"].as_str().unwrap()).unwrap();
            payload["cube_id"] = json!("other");
            mismatched[1]["content"] = json!(payload.to_string());
            assert!(
                store
                    .enqueue_due_structure_optimization(&access, "cube", 100, 100, &mismatched)
                    .await
                    .is_err()
            );
            let duplicate = [
                tasks[0].clone(),
                tasks[1].clone(),
                tasks[0].clone(),
                tasks[1].clone(),
            ];
            assert!(
                store
                    .enqueue_due_structure_optimization(&access, "cube", 100, 100, &duplicate)
                    .await
                    .is_err()
            );
            sqlx::query("CREATE TRIGGER fail_postgres_batch BEFORE INSERT ON memos_pending_tasks WHEN NEW.task_id='b-1' BEGIN SELECT RAISE(ABORT,'test'); END").execute(&store.pool).await.unwrap();
            assert!(
                store
                    .enqueue_due_structure_optimization(&access, "cube", 100, 100, &tasks)
                    .await
                    .is_err()
            );
            for table in ["memos_pending_tasks", "memos_optimizer_clock"] {
                let count: i64 = sqlx::query_scalar(&format!("SELECT COUNT(*) FROM {table}"))
                    .fetch_one(&store.pool)
                    .await
                    .unwrap();
                assert_eq!(count, 0);
            }
            sqlx::query("DROP TRIGGER fail_postgres_batch")
                .execute(&store.pool)
                .await
                .unwrap();
            assert!(
                store
                    .enqueue_due_structure_optimization(&access, "cube", 100, 100, &tasks)
                    .await
                    .unwrap()
            );
            assert!(
                !store
                    .enqueue_due_structure_optimization(&access, "cube", 201, 100, &tasks)
                    .await
                    .unwrap()
            );
            let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_pending_tasks")
                .fetch_one(&store.pool)
                .await
                .unwrap();
            assert_eq!(count, 4);
        }
    }
    #[tokio::test]
    async fn optimizer_clock_and_scope_tasks_are_atomic_and_shared() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("periodic.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = SessionId::new("periodic").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let tasks = vec![
            json!({"user_id":"root","mem_cube_id":"cube","item_id":"long","label":"graph_optimize","content":"\"LongTermMemory\""}),
            json!({"user_id":"root","mem_cube_id":"cube","item_id":"user","label":"graph_optimize","content":"\"UserMemory\""}),
        ];
        sqlx::query("CREATE TRIGGER fail_second_optimizer BEFORE INSERT ON memos_pending_tasks WHEN NEW.task_id='user' BEGIN SELECT RAISE(ABORT,'test'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .enqueue_due_structure_optimization(&access, "cube", 100, 100, &tasks)
                .await
                .is_err()
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_optimizer_clock")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_pending_tasks")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        sqlx::query("DROP TRIGGER fail_second_optimizer")
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .enqueue_due_structure_optimization(&access, "cube", 100, 100, &tasks)
                .await
                .unwrap()
        );
        let second = SqliteMemoryStore::new(&path).await.unwrap();
        assert!(
            !second
                .enqueue_due_structure_optimization(&access, "cube", 199, 100, &tasks)
                .await
                .unwrap()
        );
        assert!(
            !second
                .enqueue_due_structure_optimization(&access, "cube", 200, 100, &tasks)
                .await
                .unwrap(),
            "pending tasks prevent backlog"
        );
        sqlx::query("DELETE FROM memos_pending_tasks")
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            second
                .enqueue_due_structure_optimization(&access, "cube", 200, 100, &tasks)
                .await
                .unwrap()
        );
        assert!(
            !store
                .enqueue_due_structure_optimization(&access, "cube", 150, 100, &tasks)
                .await
                .unwrap(),
            "clock rollback cannot trigger early"
        );
        sqlx::query("DELETE FROM memos_pending_tasks")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .request_structure_optimization(&access, "cube")
            .await
            .unwrap();
        assert!(
            second
                .enqueue_due_structure_optimization(&access, "cube", 201, 100, &tasks)
                .await
                .unwrap(),
            "new graph nodes bypass the remaining timer interval"
        );
        store.ensure_session(&session, dir.path()).await.unwrap();
        let mut entry = crate::MemoryEntry::new(
            session.clone(),
            crate::MemoryScope::Project,
            "dirty-test".into(),
            "value".into(),
        )
        .with_ownership("workspace", Some("root".into()), None);
        entry.metadata = json!({"version":1,"mem_cube_id":"cube","memory_type":"LongTermMemory"});
        sqlx::query("CREATE TRIGGER fail_dirty_memory BEFORE INSERT ON memories BEGIN SELECT RAISE(ABORT,'test'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .mutate_memory_batch_in_cube(
                    &access,
                    std::slice::from_ref(&entry),
                    &[],
                    None,
                    Some("cube")
                )
                .await
                .is_err()
        );
        let last: i64 = sqlx::query_scalar("SELECT last_enqueued FROM memos_optimizer_clock")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(last, 201, "failed insertion rolls back dirty signal");
        sqlx::query("DROP TRIGGER fail_dirty_memory")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .mutate_memory_batch_in_cube(
                &access,
                std::slice::from_ref(&entry),
                &[],
                None,
                Some("cube"),
            )
            .await
            .unwrap();
        let last: i64 = sqlx::query_scalar("SELECT last_enqueued FROM memos_optimizer_clock")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(last, -86400);
    }
    #[tokio::test]
    async fn scheduler_enqueue_and_waiting_status_commit_together() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("enqueue.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("enqueue").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let payload = json!({"user_id":"root","mem_cube_id":"cube","item_id":"one","label":"add","content":"work","task_id":"business"});
        sqlx::query("CREATE TRIGGER fail_status BEFORE INSERT ON memos_task_status BEGIN SELECT RAISE(ABORT,'injected failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .enqueue_scheduler_task(&access, &payload)
                .await
                .is_err()
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_pending_tasks")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(count, 0);
        sqlx::query("DROP TRIGGER fail_status")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .enqueue_scheduler_task(&access, &payload)
            .await
            .unwrap();
        let now = chrono::Utc::now().timestamp();
        assert_eq!(
            store
                .task_status(&access, "root", "one", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "waiting"
        );
        assert_eq!(
            store
                .business_task_status(&access, "root", "business", now)
                .await
                .unwrap()
                .unwrap()["item_count"],
            1
        );
        store
            .task_started(&access, "root", "one", now)
            .await
            .unwrap();
        store
            .enqueue_scheduler_task(&access, &payload)
            .await
            .unwrap();
        assert_eq!(
            store
                .task_status(&access, "root", "one", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "in_progress",
            "idempotent enqueue preserves running status"
        );
    }
    #[tokio::test]
    async fn cancelled_delivery_is_terminal_fenced_and_batch_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("cancel.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("cancel").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        for id in ["one", "two"] {
            store.enqueue_scheduler_task(&access, &json!({"user_id":"root","mem_cube_id":"cube","item_id":id,"label":"add","content":id,"task_id":"business"})).await.unwrap();
        }
        store
            .claim_scheduler_tasks(&access, "root", "cube", "owner", 10, 30, 10)
            .await
            .unwrap();
        assert!(
            !store
                .cancel_claimed_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into()],
                    "wrong",
                    11
                )
                .await
                .unwrap()
        );
        assert!(
            !store
                .cancel_claimed_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into(), "missing".into()],
                    "owner",
                    11
                )
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .task_status(&access, "root", "one", 11)
                .await
                .unwrap()
                .unwrap()["status"],
            "in_progress"
        );
        assert!(
            store
                .cancel_claimed_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into(), "two".into()],
                    "owner",
                    12
                )
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .task_status(&access, "root", "one", 12)
                .await
                .unwrap()
                .unwrap()["status"],
            "cancelled"
        );
        assert!(
            !store
                .fail_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into()],
                    "owner",
                    "late failure",
                    13,
                    0
                )
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "new-owner", 100, 30, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }
    #[tokio::test]
    async fn scheduler_batch_acknowledgment_rolls_back_partial_completion() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("batch.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("batch").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        for id in ["one", "two"] {
            store.enqueue_scheduler_task(&access,&json!({"user_id":"root","mem_cube_id":"cube","item_id":id,"label":"add","content":id})).await.unwrap();
        }
        store
            .claim_scheduler_tasks(&access, "root", "cube", "owner", 10, 20, 10)
            .await
            .unwrap();
        let payload = |id: &str, content: &str| json!({"user_id":"root","mem_cube_id":"cube","item_id":id,"label":"add","content":content});
        assert!(
            !store
                .renew_scheduler_tasks_with_payloads(
                    &access,
                    "root",
                    "cube",
                    &[payload("one", "one"), payload("two", "tampered")],
                    "owner",
                    11,
                    100
                )
                .await
                .unwrap()
        );
        let deadline: i64 =
            sqlx::query_scalar("SELECT lease_until FROM memos_pending_tasks WHERE task_id='one'")
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert_eq!(
            deadline, 30,
            "failed group validation rolls back prior renewals"
        );
        assert!(
            !store
                .acknowledge_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into(), "missing".into()],
                    "owner",
                    11
                )
                .await
                .unwrap()
        );
        assert!(
            store
                .renew_scheduler_task(&access, "root", "cube", "one", "owner", 12, 20)
                .await
                .unwrap()
        );
        assert!(
            store
                .acknowledge_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into(), "one".into()],
                    "owner",
                    12
                )
                .await
                .is_err()
        );
        assert!(
            !store
                .acknowledge_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into(), "two".into()],
                    "wrong",
                    12
                )
                .await
                .unwrap()
        );
        assert!(
            store
                .acknowledge_scheduler_tasks(
                    &access,
                    "root",
                    "cube",
                    &["one".into(), "two".into()],
                    "owner",
                    12
                )
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "new", 40, 20, 10)
                .await
                .unwrap()
                .is_empty()
        );
    }
    #[tokio::test]
    async fn pending_scheduler_tasks_survive_restart_and_fence_stale_workers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pending.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = SessionId::new("pending").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let task = |id: &str| json!({"user_id":"root","mem_cube_id":"cube","item_id":id,"label":"add","content":id,"session_id":"pending"});
        store
            .enqueue_scheduler_task(&access, &task("one"))
            .await
            .unwrap();
        store
            .enqueue_scheduler_task(&access, &task("one"))
            .await
            .unwrap();
        store
            .enqueue_scheduler_task(&access, &task("two"))
            .await
            .unwrap();
        let mut conflict = task("one");
        conflict["content"] = json!("changed");
        assert!(
            store
                .enqueue_scheduler_task(&access, &conflict)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "old", 10, 10, 1)
                .await
                .unwrap(),
            vec![task("one")]
        );
        store.pool.close().await;
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "new", 11, 10, 10)
                .await
                .unwrap(),
            vec![task("two")]
        );
        assert!(
            !store
                .acknowledge_scheduler_task(&access, "root", "cube", "one", "new", 12)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "retry", 20, 10, 10)
                .await
                .unwrap(),
            vec![task("one")]
        );
        assert!(
            !store
                .acknowledge_scheduler_task(&access, "root", "cube", "one", "old", 20)
                .await
                .unwrap()
        );
        assert!(
            store
                .acknowledge_scheduler_task(&access, "root", "cube", "one", "retry", 21)
                .await
                .unwrap()
        );
        assert!(
            !store
                .acknowledge_scheduler_task(&access, "root", "cube", "two", "new", 21)
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_scheduler_tasks(&access, "stranger", "cube", "bad", 22, 10, 10)
                .await
                .is_err()
        );
        store.delete_memos_cube(&access, "cube").await.unwrap();
        assert!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "retry", 22, 10, 10)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn scheduler_renewal_preserves_live_ownership_and_never_revives_expired_leases() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("renew.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("renew").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let task = json!({"user_id":"root","mem_cube_id":"cube","item_id":"one","label":"add","content":"work"});
        store.enqueue_scheduler_task(&access, &task).await.unwrap();
        store
            .claim_scheduler_tasks(&access, "root", "cube", "owner", 10, 10, 1)
            .await
            .unwrap();
        assert!(
            !store
                .renew_scheduler_task(&access, "root", "cube", "one", "wrong", 11, 30)
                .await
                .unwrap()
        );
        assert!(
            store
                .renew_scheduler_task(&access, "root", "cube", "one", "owner", 15, 30)
                .await
                .unwrap()
        );
        assert!(
            store
                .renew_scheduler_task(&access, "root", "cube", "one", "owner", 16, 1)
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "other", 20, 10, 1)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .renew_scheduler_task(&access, "root", "cube", "one", "owner", 45, 30)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .claim_scheduler_tasks(&access, "root", "cube", "new", 45, 10, 1)
                .await
                .unwrap(),
            vec![task]
        );
        assert!(
            !store
                .renew_scheduler_task(&access, "root", "cube", "one", "owner", 46, 30)
                .await
                .unwrap()
        );
        assert!(
            store
                .renew_scheduler_task(&access, "root", "cube", "one", "new", 46, 30)
                .await
                .unwrap()
        );
        assert!(
            store
                .renew_scheduler_task(&access, "root", "cube", "one", "new", 46, 0)
                .await
                .is_err()
        );
        assert!(
            store
                .renew_scheduler_task(&access, "stranger", "cube", "one", "new", 46, 30)
                .await
                .is_err()
        );
        store.delete_memos_cube(&access, "cube").await.unwrap();
        assert!(
            store
                .renew_scheduler_task(&access, "root", "cube", "one", "new", 46, 30)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn activation_cache_is_atomic_scoped_and_durable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("activation.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = SessionId::new("activation").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let payload = json!({"composed_text_memory":"tea","text_memories":["tea"],"timestamp":"2026-10-12T00:00:00Z","cache":{"memory":"System: tea"}});
        let event = json!({"item_id":"activation-event","user_id":"root","mem_cube_id":"cube"});
        assert_eq!(
            store
                .replace_activation_cache(&access, "root", "cube", 0, &payload, &event)
                .await
                .unwrap(),
            1
        );
        let mut changed = payload.clone();
        changed["composed_text_memory"] = json!("coffee");
        assert!(
            store
                .replace_activation_cache(&access, "root", "cube", 1, &changed, &event)
                .await
                .is_err()
        );
        assert!(
            store
                .replace_activation_cache(
                    &access,
                    "root",
                    "cube",
                    0,
                    &changed,
                    &json!({"item_id":"other","user_id":"root","mem_cube_id":"cube"})
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .activation_cache(&access, "root", "cube")
                .await
                .unwrap(),
            Some((1, payload.clone()))
        );
        assert_eq!(
            store
                .memory_events(&access, "root", "cube", 0, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .activation_cache(&access, "stranger", "cube")
                .await
                .is_err()
        );
        store.pool.close().await;
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(
            store
                .activation_cache(&access, "root", "cube")
                .await
                .unwrap(),
            Some((1, payload.clone()))
        );
        assert_eq!(
            store
                .replace_activation_cache_with_event(&access, "root", "cube", 1, &changed, None)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .activation_cache(&access, "root", "cube")
                .await
                .unwrap(),
            Some((2, changed.clone()))
        );
        assert_eq!(
            store
                .memory_events(&access, "root", "cube", 0, 10)
                .await
                .unwrap()
                .len(),
            1
        );
        store.delete_memos_cube(&access, "cube").await.unwrap();
        assert!(
            store
                .replace_activation_cache(&access, "root", "cube", 2, &changed, &event)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn working_monitor_cas_is_durable_and_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("working.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = SessionId::new("working").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let payload = json!({"user_id":"root","mem_cube_id":"cube","memories":[]});
        let mut invalid = payload.clone();
        invalid["last_retrieval_at"] = json!("invalid");
        assert!(
            store
                .replace_working_monitor(&access, "root", "cube", 0, &invalid)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .replace_working_monitor(&access, "root", "cube", 0, &payload)
                .await
                .unwrap(),
            1
        );
        assert!(
            store
                .replace_working_monitor(&access, "root", "cube", 0, &payload)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .replace_working_monitor(&access, "root", "cube", 1, &payload)
                .await
                .unwrap(),
            2
        );
        store.ensure_session(&session, dir.path()).await.unwrap();
        let mut entry = crate::MemoryEntry::new(
            session.clone(),
            crate::MemoryScope::Session,
            "fact".into(),
            "before".into(),
        )
        .with_ownership("workspace", Some("root".into()), None);
        entry.metadata = json!({"mem_cube_id":"cube"});
        store
            .mutate_memory_batch(&access, &[entry.clone()], &[], None)
            .await
            .unwrap();
        let snapshot_payload = json!({"user_id":"root","mem_cube_id":"cube","memories":[{"tree_memory_item":{"id":entry.id}}]});
        sqlx::query("UPDATE memories SET value='after' WHERE id=?")
            .bind(&entry.id)
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .replace_working_monitor_with_snapshots(
                    &access,
                    "root",
                    "cube",
                    2,
                    &snapshot_payload,
                    Some(&[entry])
                )
                .await
                .is_err()
        );
        assert!(
            store
                .replace_working_monitor(&access, "root", "cube", 1, &payload)
                .await
                .is_err()
        );
        let event = json!({"item_id":"working-event","user_id":"root","mem_cube_id":"cube"});
        assert!(
            store
                .replace_working_monitor_with_events(
                    &access,
                    "root",
                    "cube",
                    2,
                    &payload,
                    None,
                    &[event.clone(), event]
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .working_monitor(&access, "root", "cube")
                .await
                .unwrap(),
            Some((2, payload.clone()))
        );
        assert!(
            store
                .memory_events(&access, "root", "cube", 0, 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .working_monitor(&access, "stranger", "cube")
                .await
                .is_err()
        );
        assert_eq!(
            store
                .replace_activation_monitor(&access, "root", "cube", 0, &payload, &[])
                .await
                .unwrap(),
            1
        );
        assert!(
            store
                .replace_activation_monitor(&access, "root", "cube", 0, &payload, &[])
                .await
                .is_err()
        );
        assert!(
            store
                .activation_monitor(&access, "stranger", "cube")
                .await
                .is_err()
        );
        store.pool.close().await;
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(
            store
                .working_monitor(&access, "root", "cube")
                .await
                .unwrap(),
            Some((2, payload.clone()))
        );
        assert_eq!(
            store
                .activation_monitor(&access, "root", "cube")
                .await
                .unwrap(),
            Some((1, payload.clone()))
        );
        store.delete_memos_cube(&access, "cube").await.unwrap();
        assert!(
            store
                .replace_working_monitor(&access, "root", "cube", 2, &payload)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn activation_selection_rejects_changed_working_source() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("source.sqlite"))
            .await
            .unwrap();
        let session = SessionId::new("source").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let payload = json!({"user_id":"root","mem_cube_id":"cube","memories":[]});
        assert_eq!(
            store
                .replace_activation_monitor_from_working(
                    &access,
                    "root",
                    "cube",
                    0,
                    0,
                    &payload,
                    &[]
                )
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .replace_working_monitor(&access, "root", "cube", 0, &payload)
                .await
                .unwrap(),
            1
        );
        assert!(
            store
                .replace_activation_monitor_from_working(
                    &access,
                    "root",
                    "cube",
                    1,
                    0,
                    &payload,
                    &[]
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .activation_monitor(&access, "root", "cube")
                .await
                .unwrap(),
            Some((1, payload.clone()))
        );
        assert_eq!(
            store
                .replace_activation_monitor_from_working(
                    &access,
                    "root",
                    "cube",
                    1,
                    1,
                    &payload,
                    &[]
                )
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            store
                .replace_working_monitor(&access, "root", "cube", 1, &payload)
                .await
                .unwrap(),
            2
        );
        assert!(
            store
                .replace_activation_monitor_from_working(
                    &access,
                    "root",
                    "cube",
                    2,
                    1,
                    &payload,
                    &[]
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .activation_monitor(&access, "root", "cube")
                .await
                .unwrap(),
            Some((2, payload.clone()))
        );
        assert_eq!(
            store
                .replace_activation_monitor_from_working(
                    &access,
                    "root",
                    "cube",
                    2,
                    2,
                    &payload,
                    &[]
                )
                .await
                .unwrap(),
            3
        );
    }
    #[tokio::test]
    async fn query_monitor_survives_reopen_bounds_and_rejects_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("monitor.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = SessionId::new("monitor").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let item = |id: &str| json!({"item_id":id,"user_id":"root","mem_cube_id":"cube","query_text":id,"keywords":["tea"],"timestamp":"2026-10-12T12:00:00Z"});
        store
            .append_query_monitor(
                &access,
                "root",
                "cube",
                &[item("one"), item("two"), item("three")],
                2,
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .query_monitor_items(&access, "root", "cube")
                .await
                .unwrap(),
            vec![item("two"), item("three")]
        );
        let mut conflict = item("three");
        conflict["query_text"] = "changed".into();
        assert!(
            store
                .append_query_monitor(&access, "root", "cube", &[item("four"), conflict], 2)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .query_monitor_items(&access, "root", "cube")
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(
            store
                .query_monitor_items(&access, "stranger", "cube")
                .await
                .is_err()
        );
        store.pool.close().await;
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(
            store
                .query_monitor_items(&access, "root", "cube")
                .await
                .unwrap(),
            vec![item("two"), item("three")]
        );
        store.delete_memos_cube(&access, "cube").await.unwrap();
        assert!(
            store
                .query_monitor_items(&access, "root", "cube")
                .await
                .is_err()
        );
        assert!(
            store
                .append_query_monitor(&access, "root", "cube", &[item("four")], 2)
                .await
                .is_err()
        );
    }
    #[tokio::test]
    async fn task_tracking_persists_aggregates_and_expires_without_resurrecting_old_members() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = SessionId::new("tasks").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("alice".into()), None);
        store
            .task_completed(&access, "alice", "missing", 1)
            .await
            .unwrap();
        assert!(
            store
                .tasks_for_user(&access, "alice", 1)
                .await
                .unwrap()
                .is_empty()
        );
        for task in ["one", "two"] {
            store
                .task_submitted(&access, "alice", task, "add", "cube", Some("batch"), 10)
                .await
                .unwrap();
        }
        assert_eq!(
            store
                .business_task_status(&access, "alice", "batch", 11)
                .await
                .unwrap()
                .unwrap()["status"],
            "in_progress"
        );
        store
            .task_started(&access, "alice", "one", 12)
            .await
            .unwrap();
        store
            .task_completed(&access, "alice", "one", 13)
            .await
            .unwrap();
        store
            .task_failed(&access, "alice", "two", "failure", 14)
            .await
            .unwrap();
        let batch = store
            .business_task_status(&access, "alice", "batch", 15)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(batch["status"], "failed");
        assert_eq!(batch["errors"], json!(["failure"]));
        assert_eq!(batch["item_count"], 2);
        assert!(store.tasks_for_user(&access, "bob", 15).await.is_err());
        assert!(store.tasks_for_workspace(&access, 15).await.is_err());
        let mut admin = access.clone();
        admin.system = true;
        assert_eq!(
            store.tasks_for_workspace(&admin, 15).await.unwrap()["alice"].len(),
            2
        );
        assert!(
            store
                .task_status(&access, "alice", "missing", 15)
                .await
                .unwrap()
                .is_none()
        );
        let mut foreign = access.clone();
        foreign.workspace_id = "other".into();
        assert!(
            store
                .tasks_for_user(&foreign, "alice", 15)
                .await
                .unwrap()
                .is_empty()
        );
        store.pool.close().await;
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(
            store.tasks_for_user(&access, "alice", 15).await.unwrap()["one"]["task_type"],
            "add"
        );
        store
            .task_completed(&access, "alice", "two", 20)
            .await
            .unwrap();
        assert_eq!(
            store
                .business_task_status(&access, "alice", "batch", 21)
                .await
                .unwrap()
                .unwrap()["status"],
            "completed"
        );
        assert!(
            store
                .tasks_for_user(&access, "alice", 604820)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .business_task_status(&access, "alice", "batch", 604820)
                .await
                .unwrap()
                .is_none()
        );
        store
            .task_submitted(
                &access,
                "alice",
                "new",
                "read",
                "cube",
                Some("batch"),
                604821,
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .business_task_status(&access, "alice", "batch", 604822)
                .await
                .unwrap()
                .unwrap()["item_count"],
            1
        );
        store
            .task_started(&access, "alice", "unknown", 604823)
            .await
            .unwrap();
        assert_eq!(
            store
                .tasks_for_user(&access, "alice", 604824)
                .await
                .unwrap()["unknown"]["status"],
            "in_progress"
        );
    }
}
