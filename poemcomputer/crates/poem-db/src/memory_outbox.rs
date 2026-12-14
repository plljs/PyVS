//! Durable change notification queue. Jobs contain identity, never credentials or memory text.
use crate::{DatabaseError, DatabaseResult, MemoryAccessContext, sqlite_async::SqliteMemoryStore};
use sqlx::{Row, SqlitePool};

pub(crate) async fn initialize(pool: &SqlitePool) -> DatabaseResult<()> {
    sqlx::raw_sql("CREATE TABLE IF NOT EXISTS memory_vector_jobs (
      memory_id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, thread_id TEXT NOT NULL,
      scope TEXT NOT NULL, owner_user_id TEXT, owner_agent_id TEXT,
      revision INTEGER NOT NULL DEFAULT 1, attempts INTEGER NOT NULL DEFAULT 0,
      next_attempt_at INTEGER NOT NULL DEFAULT 0, lease_until INTEGER NOT NULL DEFAULT 0,
      lease_token TEXT);
      CREATE INDEX IF NOT EXISTS idx_vector_jobs_due ON memory_vector_jobs(next_attempt_at,lease_until);")
        .execute(pool).await.map_err(DatabaseError::Sqlite)?;
    for (name, event, prefix) in [
        ("vector_job_insert", "AFTER INSERT", "NEW"),
        (
            "vector_job_update",
            "AFTER UPDATE OF value,metadata_json,deleted_at,embedding_version,workspace_id,scope,owner_user_id,owner_agent_id",
            "NEW",
        ),
        ("vector_job_delete", "AFTER DELETE", "OLD"),
    ] {
        let sql=format!("CREATE TRIGGER IF NOT EXISTS {name} {event} ON memories BEGIN
          INSERT INTO memory_vector_jobs(memory_id,workspace_id,thread_id,scope,owner_user_id,owner_agent_id)
          VALUES({prefix}.id,{prefix}.workspace_id,{prefix}.thread_id,{prefix}.scope,{prefix}.owner_user_id,{prefix}.owner_agent_id)
          ON CONFLICT(memory_id) DO UPDATE SET workspace_id=excluded.workspace_id,thread_id=excluded.thread_id,
          scope=excluded.scope,owner_user_id=excluded.owner_user_id,owner_agent_id=excluded.owner_agent_id,
          revision=memory_vector_jobs.revision+1,attempts=0,next_attempt_at=0,lease_until=0,lease_token=NULL; END;");
        sqlx::raw_sql(&sql)
            .execute(pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct VectorSyncJob {
    memory_id: String,
    revision: i64,
    attempts: i64,
    token: String,
}

impl VectorSyncJob {
    pub fn memory_id(&self) -> &str {
        &self.memory_id
    }
}

impl SqliteMemoryStore {
    /// Explicit rebuild queues existing authorized rows, including tombstones.
    pub async fn enqueue_vector_rebuild(
        &self,
        access: &MemoryAccessContext,
    ) -> DatabaseResult<usize> {
        use crate::MemoryStore;
        let entries = self.export_memories(access).await?.entries;
        for entry in &entries {
            sqlx::query("INSERT INTO memory_vector_jobs(memory_id,workspace_id,thread_id,scope,owner_user_id,owner_agent_id)
              VALUES(?,?,?,?,?,?) ON CONFLICT(memory_id) DO UPDATE SET revision=revision+1,next_attempt_at=0,lease_until=0,lease_token=NULL")
                .bind(&entry.id).bind(&entry.workspace_id).bind(entry.thread_id.as_str()).bind(entry.scope.as_str())
                .bind(&entry.owner_user_id).bind(&entry.owner_agent_id).execute(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        }
        Ok(entries.len())
    }
    /// Atomically lease one authorized job. Expired leases survive process restarts.
    pub async fn claim_vector_job(
        &self,
        access: &MemoryAccessContext,
        now: i64,
        lease_seconds: i64,
    ) -> DatabaseResult<Option<VectorSyncJob>> {
        if !(1..=3600).contains(&lease_seconds) || now < 0 {
            return Err(DatabaseError::InvalidInput(
                "invalid synchronization lease".into(),
            ));
        }
        let token = uuid::Uuid::now_v7().to_string();
        let rows=sqlx::query("UPDATE memory_vector_jobs SET lease_token=?,lease_until=? WHERE memory_id=(
          SELECT memory_id FROM memory_vector_jobs WHERE next_attempt_at<=? AND lease_until<=? AND
          (? OR ((workspace_id='' OR workspace_id=? OR ?) AND
          (? OR scope!='session' OR thread_id=?) AND (scope!='user' OR owner_user_id IS NOT NULL) AND
          (scope!='agent' OR owner_agent_id IS NOT NULL) AND
          (owner_user_id IS NULL OR owner_user_id=?) AND (owner_agent_id IS NULL OR owner_agent_id=?)))
          ORDER BY next_attempt_at,memory_id LIMIT 1) RETURNING memory_id,revision,attempts")
          .bind(&token).bind(now.saturating_add(lease_seconds)).bind(now).bind(now)
          .bind(access.system).bind(&access.workspace_id).bind(access.allow_cross_workspace)
          .bind(access.allow_cross_session).bind(&access.session_id).bind(&access.user_id).bind(&access.agent_id)
          .fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        Ok(rows.into_iter().next().map(|r| VectorSyncJob {
            memory_id: r.get("memory_id"),
            revision: r.get("revision"),
            attempts: r.get("attempts"),
            token,
        }))
    }

    /// Only the current lease can acknowledge work; superseded generations remain pending.
    pub async fn acknowledge_vector_job(&self, job: &VectorSyncJob) -> DatabaseResult<bool> {
        let acknowledged=sqlx::query("UPDATE memory_vector_jobs SET next_attempt_at=9223372036854775807,lease_until=0,lease_token=NULL WHERE memory_id=? AND revision=? AND lease_token=?")
            .bind(&job.memory_id).bind(job.revision).bind(&job.token).execute(&self.pool).await.map_err(DatabaseError::Sqlite)?.rows_affected()==1;
        if !acknowledged {
            // A stale HTTP request may finish after the newer generation was already sent.
            // Retain the identity even after success so a corrective current-state job survives.
            sqlx::query("UPDATE memory_vector_jobs SET revision=revision+1,next_attempt_at=0,lease_until=0,lease_token=NULL WHERE memory_id=?")
                .bind(&job.memory_id).execute(&self.pool).await.map_err(DatabaseError::Sqlite)?;
        }
        Ok(acknowledged)
    }

    /// Persist bounded exponential backoff without persisting secrets from remote errors.
    pub async fn retry_vector_job(&self, job: &VectorSyncJob, now: i64) -> DatabaseResult<bool> {
        let delay = 5_i64
            .saturating_mul(1_i64 << job.attempts.clamp(0, 10))
            .min(3600);
        Ok(sqlx::query("UPDATE memory_vector_jobs SET attempts=attempts+1,next_attempt_at=?,lease_until=0,lease_token=NULL WHERE memory_id=? AND revision=? AND lease_token=?")
            .bind(now.saturating_add(delay)).bind(&job.memory_id).bind(job.revision).bind(&job.token)
            .execute(&self.pool).await.map_err(DatabaseError::Sqlite)?.rows_affected()==1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemoryEntry, MemoryScope, MemoryStore};
    use poem_protocol::SessionId;
    #[tokio::test]
    async fn durable_queue_recovers_leases_and_rejects_stale_acknowledgments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = SessionId::new("outbox").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access = MemoryAccessContext::for_session("one", &session, None, None);
        let mut entry = MemoryEntry::new(
            session.clone(),
            MemoryScope::Project,
            "key".into(),
            "first".into(),
        );
        entry.workspace_id = "one".into();
        store.save_memory(entry.clone()).await.unwrap();
        let foreign = MemoryAccessContext::for_session("two", &session, None, None);
        assert!(
            store
                .claim_vector_job(&foreign, 10, 30)
                .await
                .unwrap()
                .is_none()
        );
        let first = store
            .claim_vector_job(&access, 10, 30)
            .await
            .unwrap()
            .unwrap();
        assert!(
            store
                .claim_vector_job(&access, 11, 30)
                .await
                .unwrap()
                .is_none()
        );
        store.pool.close().await;
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let recovered = store
            .claim_vector_job(&access, 40, 30)
            .await
            .unwrap()
            .unwrap();
        assert!(!store.acknowledge_vector_job(&first).await.unwrap());
        assert!(!store.retry_vector_job(&recovered, 40).await.unwrap());
        let recovered = store
            .claim_vector_job(&access, 40, 30)
            .await
            .unwrap()
            .unwrap();
        assert!(store.retry_vector_job(&recovered, 40).await.unwrap());
        assert!(
            store
                .claim_vector_job(&access, 44, 30)
                .await
                .unwrap()
                .is_none()
        );
        let retry = store
            .claim_vector_job(&access, 45, 30)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(retry.attempts, 1);
        entry.value = "second".into();
        store.save_memory(entry.clone()).await.unwrap();
        assert!(!store.acknowledge_vector_job(&retry).await.unwrap());
        let newest = store
            .claim_vector_job(&access, 46, 30)
            .await
            .unwrap()
            .unwrap();
        assert!(newest.revision > retry.revision);
        assert!(store.acknowledge_vector_job(&newest).await.unwrap());
        assert!(
            store
                .claim_vector_job(&access, 47, 30)
                .await
                .unwrap()
                .is_none()
        );
        assert!(!store.acknowledge_vector_job(&retry).await.unwrap());
        let repair = store
            .claim_vector_job(&access, 48, 30)
            .await
            .unwrap()
            .unwrap();
        assert!(store.acknowledge_vector_job(&repair).await.unwrap());
        sqlx::query("DELETE FROM memories WHERE id=?")
            .bind(&entry.id)
            .execute(&store.pool)
            .await
            .unwrap();
        assert!(
            store
                .claim_vector_job(&access, 50, 30)
                .await
                .unwrap()
                .is_some()
        );
    }
}
