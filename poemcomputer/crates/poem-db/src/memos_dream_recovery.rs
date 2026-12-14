//! Heartbeats and expired-run discovery for Dream workers.
use crate::{DatabaseError, DatabaseResult, MemoryAccessContext, sqlite_async::SqliteMemoryStore};

pub type ExpiredDreamRun = (String, String, String, String, Option<String>);

impl SqliteMemoryStore {
    /// Persist one successful ADD batch under the scheduler ACL and writer lock.
    /// Repeated IDs move to a new sequence so an older Dream cannot ACK an update.
    pub async fn record_dream_signals(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        ids: &[String],
    ) -> DatabaseResult<()> {
        if ids.len() > 10000
            || ids.iter().any(|id| {
                id.trim().is_empty() || id.len() > 4096 || id.chars().any(char::is_control)
            })
        {
            return Err(DatabaseError::InvalidInput(
                "invalid Dream ADD signal batch".into(),
            ));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        for id in ids.iter().collect::<std::collections::BTreeSet<_>>() {
            sqlx::query("INSERT INTO memos_dream_signals(workspace,user_id,cube_id,memory_id) VALUES(?,?,?,?) ON CONFLICT(workspace,user_id,cube_id,memory_id) DO UPDATE SET sequence=excluded.sequence")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(id).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }

    /// Discover enabled-runtime trigger candidates; invoking the model remains
    /// a caller decision. Every discovered identity is authorized again at claim.
    pub async fn pending_dream_signal_scopes(
        &self,
        access: &MemoryAccessContext,
        cubes: Option<&[String]>,
        threshold: usize,
    ) -> DatabaseResult<Vec<(String, String, String)>> {
        if !access.system || !(1..=10000).contains(&threshold) {
            return Err(DatabaseError::InvalidInput(
                "Dream signal discovery requires system context and a valid threshold".into(),
            ));
        }
        let cubes = cubes
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| DatabaseError::InvalidInput(error.to_string()))?;
        sqlx::query_as("SELECT s.workspace,s.user_id,s.cube_id FROM memos_dream_signals s JOIN memos_cubes c ON c.workspace=s.workspace AND c.cube_id=s.cube_id AND c.is_active=1 JOIN memos_users u ON u.workspace=s.workspace AND u.user_id=s.user_id AND u.is_active=1 WHERE (? OR s.workspace=?) AND (? IS NULL OR s.user_id=?) AND (? IS NULL OR s.cube_id IN (SELECT value FROM json_each(?))) AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=s.workspace AND a.cube_id=s.cube_id AND a.user_id=s.user_id)) AND NOT EXISTS(SELECT 1 FROM memos_dream_runs r WHERE r.workspace=s.workspace AND r.user_id=s.user_id AND r.cube_id=s.cube_id) GROUP BY s.workspace,s.user_id,s.cube_id HAVING COUNT(*)>=? ORDER BY MIN(s.sequence),s.workspace,s.user_id,s.cube_id LIMIT 100")
            .bind(access.allow_cross_workspace).bind(&access.workspace_id).bind(&access.user_id).bind(&access.user_id).bind(&cubes).bind(&cubes).bind(threshold as i64)
            .fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)
    }

    /// Atomically fence a failed worker and retain its plan for bounded retry.
    /// Repeated failure notifications for the same delivery do not count twice.
    pub async fn schedule_dream_retry(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        error: &str,
        now: i64,
    ) -> DatabaseResult<bool> {
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let owned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_dream_runs r JOIN memos_dream_leases l USING(workspace,user_id,cube_id,task_id) WHERE r.workspace=? AND r.user_id=? AND r.cube_id=? AND r.task_id=? AND l.lease_until>0")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if owned == 0 {
            return Ok(false);
        }
        let previous: Option<i64> = sqlx::query_scalar("SELECT attempts FROM memos_dream_retries WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let previous = previous.unwrap_or(0);
        if !(0..5).contains(&previous) {
            return Err(DatabaseError::InvalidInput(
                "invalid Dream retry state".into(),
            ));
        }
        let attempts = previous + 1;
        let next = now.saturating_add(30_i64.saturating_mul(1 << (attempts - 1)));
        let failed_at = chrono::DateTime::from_timestamp(now, 0)
            .ok_or_else(|| DatabaseError::InvalidInput("invalid Dream retry clock".into()))?
            .to_rfc3339();
        let retry_at = if attempts < 5 {
            Some(
                chrono::DateTime::from_timestamp(next, 0)
                    .ok_or_else(|| DatabaseError::InvalidInput("invalid Dream retry clock".into()))?
                    .to_rfc3339(),
            )
        } else {
            None
        };
        Self::change_task_status_in_transaction(&mut tx, access, user, task,
            serde_json::json!({"status":"failed","task_type":"mem_dream","mem_cube_id":cube,"error":error,"failed_at":failed_at,"retry_at":retry_at,"retry_count":attempts,"retry_exhausted":attempts>=5}), false, false, now).await?;
        sqlx::query("INSERT INTO memos_dream_retries(workspace,user_id,cube_id,task_id,attempts,next_attempt_at) VALUES(?,?,?,?,?,?) ON CONFLICT(workspace,user_id,cube_id) DO UPDATE SET task_id=excluded.task_id,attempts=excluded.attempts,next_attempt_at=excluded.next_attempt_at")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(attempts).bind(next).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("UPDATE memos_dream_leases SET lease_until=0 WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }

    pub(crate) async fn dream_run_is_live(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        now: i64,
    ) -> DatabaseResult<bool> {
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_dream_runs r JOIN memos_dream_leases l USING(workspace,user_id,cube_id,task_id) WHERE r.workspace=? AND r.user_id=? AND r.cube_id=? AND r.task_id=? AND l.lease_until>?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(now).fetch_one(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        Ok(count == 1)
    }

    pub async fn renew_dream_run(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        task: &str,
        now: i64,
    ) -> DatabaseResult<bool> {
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        if !Self::dream_run_is_live(&mut tx, access, user, cube, task, now).await? {
            return Ok(false);
        }
        sqlx::query("UPDATE memos_dream_leases SET lease_until=MAX(lease_until,?) WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(now.saturating_add(120)).bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }

    pub async fn expired_dream_runs(
        &self,
        access: &MemoryAccessContext,
        cubes: Option<&[String]>,
        now: i64,
    ) -> DatabaseResult<Vec<ExpiredDreamRun>> {
        if !access.system {
            return Err(DatabaseError::InvalidInput(
                "Dream recovery discovery requires system context".into(),
            ));
        }
        let cubes = cubes
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| DatabaseError::InvalidInput(e.to_string()))?;
        sqlx::query_as("SELECT r.workspace,r.user_id,r.cube_id,r.task_id,l.access_json FROM memos_dream_runs r LEFT JOIN memos_dream_leases l USING(workspace,user_id,cube_id,task_id) LEFT JOIN memos_dream_retries q USING(workspace,user_id,cube_id,task_id) JOIN memos_cubes c ON c.workspace=r.workspace AND c.cube_id=r.cube_id AND c.is_active=1 JOIN memos_users u ON u.workspace=r.workspace AND u.user_id=r.user_id AND u.is_active=1 WHERE COALESCE(l.lease_until,0)<=? AND (q.task_id IS NULL OR (q.next_attempt_at<=? AND q.attempts<5)) AND (? OR r.workspace=?) AND (? IS NULL OR r.user_id=?) AND (? IS NULL OR r.cube_id IN (SELECT value FROM json_each(?))) AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=r.workspace AND a.cube_id=r.cube_id AND a.user_id=r.user_id)) ORDER BY COALESCE(q.next_attempt_at,l.lease_until,0),r.workspace,r.user_id,r.cube_id LIMIT 100")
            .bind(now).bind(now).bind(access.allow_cross_workspace).bind(&access.workspace_id).bind(&access.user_id).bind(&access.user_id).bind(&cubes).bind(&cubes)
            .fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retry_backoff_is_durable_bounded_idempotent_and_preserves_staged_plan() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("retry.sqlite");
        let mut store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("retry").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        store
            .claim_dream_run(&access, "owner", "cube", "attempt-0")
            .await
            .unwrap()
            .unwrap();
        let plan = crate::memos_dream_plan::DreamCommitPlan {
            through_sequence: 0,
            writes: vec![],
            sources: vec![],
            hook_results: None,
        };
        store
            .stage_dream_plan(&access, "cube", "attempt-0", &plan)
            .await
            .unwrap();
        let now = chrono::Utc::now().timestamp();
        let system = MemoryAccessContext::system();
        sqlx::query("CREATE TRIGGER fail_retry_status BEFORE INSERT ON memos_task_status BEGIN SELECT RAISE(ABORT,'injected retry status failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .schedule_dream_retry(&access, "owner", "cube", "attempt-0", "transient", now)
                .await
                .is_err()
        );
        assert!(
            store
                .renew_dream_run(&access, "owner", "cube", "attempt-0", now)
                .await
                .unwrap()
        );
        let retries: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_dream_retries")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(retries, 0);
        sqlx::query("DROP TRIGGER fail_retry_status")
            .execute(&store.pool)
            .await
            .unwrap();
        let mut task = "attempt-0".to_string();
        for attempt in 1..=5 {
            assert!(
                store
                    .schedule_dream_retry(&access, "owner", "cube", &task, "transient", now)
                    .await
                    .unwrap()
            );
            assert!(
                !store
                    .schedule_dream_retry(&access, "owner", "cube", &task, "duplicate", now)
                    .await
                    .unwrap()
            );
            assert!(
                !store
                    .renew_dream_run(&access, "owner", "cube", &task, now)
                    .await
                    .unwrap()
            );
            assert!(
                store
                    .commit_dream_outputs(&access, "cube", vec![], &[], &task, 0)
                    .await
                    .is_err()
            );
            let status = store
                .task_status(&access, "owner", &task, now)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(status["retry_count"], attempt);
            assert_eq!(status["retry_exhausted"], attempt == 5);
            let due = now + 30 * (1 << (attempt - 1));
            drop(store);
            store = SqliteMemoryStore::new(&path).await.unwrap();
            assert!(
                store
                    .expired_dream_runs(&system, None, due - 1)
                    .await
                    .unwrap()
                    .is_empty()
            );
            let next = format!("attempt-{attempt}");
            assert!(
                store
                    .claim_expired_dream_run(&access, "owner", "cube", &next, &task, due - 1)
                    .await
                    .unwrap()
                    .is_none()
            );
            if attempt < 5 {
                assert_eq!(
                    store
                        .expired_dream_runs(&system, None, due)
                        .await
                        .unwrap()
                        .len(),
                    1
                );
                store
                    .claim_expired_dream_run(&access, "owner", "cube", &next, &task, due)
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    store.dream_plan(&access, "cube", &next).await.unwrap(),
                    Some(plan.clone())
                );
                task = next;
            } else {
                assert!(status["retry_at"].is_null());
                assert!(
                    store
                        .expired_dream_runs(&system, None, due + 10000)
                        .await
                        .unwrap()
                        .is_empty()
                );
                assert!(
                    store
                        .claim_expired_dream_run(
                            &access,
                            "owner",
                            "cube",
                            &next,
                            &task,
                            due + 10000
                        )
                        .await
                        .unwrap()
                        .is_none()
                );
            }
        }
        store
            .claim_dream_run_replacing(&access, "owner", "cube", "manual", Some(&task))
            .await
            .unwrap()
            .unwrap();
        assert!(
            store
                .schedule_dream_retry(&access, "owner", "cube", "manual", "transient", now)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .task_status(&access, "owner", "manual", now)
                .await
                .unwrap()
                .unwrap()["retry_count"],
            1
        );
        store
            .claim_expired_dream_run(&access, "owner", "cube", "success", "manual", now + 30)
            .await
            .unwrap()
            .unwrap();
        store
            .commit_dream_outputs(&access, "cube", vec![], &[], "success", 0)
            .await
            .unwrap();
        assert!(
            store
                .expired_dream_runs(&system, None, now + 10000)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn heartbeat_fences_expiration_takeover_and_preserves_original_context() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recovery.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("original-session").unwrap();
        let access = MemoryAccessContext::for_session(
            "workspace",
            &session,
            Some("owner".into()),
            Some("agent".into()),
        );
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        store
            .claim_dream_run(&access, "owner", "cube", "old")
            .await
            .unwrap()
            .unwrap();
        let now = chrono::Utc::now().timestamp();
        assert!(store.expired_dream_runs(&access, None, now).await.is_err());
        let system = MemoryAccessContext::system();
        assert!(
            store
                .expired_dream_runs(&system, None, now)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .claim_expired_dream_run(&access, "owner", "cube", "competitor", "old", now)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .renew_dream_run(&access, "owner", "cube", "old", now + 60)
                .await
                .unwrap()
        );
        assert!(
            store
                .expired_dream_runs(&system, None, now + 121)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .renew_dream_run(&access, "owner", "cube", "old", now + 180)
                .await
                .unwrap()
        );
        let rows = store
            .expired_dream_runs(&system, None, now + 180)
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        let original: MemoryAccessContext =
            serde_json::from_str(rows[0].4.as_ref().unwrap()).unwrap();
        assert_eq!(original, access);
        assert!(
            store
                .expired_dream_runs(&system, Some(&[]), now + 180)
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("UPDATE memos_dream_leases SET lease_until=0")
            .execute(&store.pool)
            .await
            .unwrap();
        let plan = crate::memos_dream_plan::DreamCommitPlan {
            through_sequence: 0,
            writes: vec![],
            sources: vec![],
            hook_results: None,
        };
        assert!(
            store
                .stage_dream_plan(&access, "cube", "old", &plan)
                .await
                .is_err()
        );
        assert!(
            store
                .commit_dream_outputs(&access, "cube", vec![], &[], "old", 0)
                .await
                .is_err()
        );
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        store
            .claim_expired_dream_run(&access, "owner", "cube", "new", "old", now)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !store
                .renew_dream_run(&access, "owner", "cube", "old", now)
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_expired_dream_run(&access, "owner", "cube", "late", "old", now)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .claim_expired_dream_run(&access, "owner", "cube", "premature", "new", now)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .commit_dream_outputs(&access, "cube", vec![], &[], "old", 0)
                .await
                .is_err()
        );
        store
            .commit_dream_outputs(&access, "cube", vec![], &[], "new", 0)
            .await
            .unwrap();
        assert!(
            store
                .expired_dream_runs(&system, None, now + 1000)
                .await
                .unwrap()
                .is_empty()
        );
    }
}
