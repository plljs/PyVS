//! At-least-once delivery of committed Dream hook batches.
use crate::{DatabaseError, DatabaseResult, MemoryAccessContext, sqlite_async::SqliteMemoryStore};

pub struct DreamHookDelivery {
    pub task_id: String,
    pub token: String,
    pub results: Vec<serde_json::Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn hook_outbox_is_atomic_durable_and_fences_expired_delivery_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hooks.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("hooks").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        store
            .claim_dream_run(&access, "owner", "cube", "hook-task")
            .await
            .unwrap()
            .unwrap();
        let results = vec![serde_json::json!({"cluster_id":"c","actions":[]})];
        let plan = crate::memos_dream_plan::DreamCommitPlan {
            through_sequence: 0,
            writes: vec![],
            sources: vec![],
            hook_results: Some(results.clone()),
        };
        store
            .stage_dream_plan(&access, "cube", "hook-task", &plan)
            .await
            .unwrap();
        sqlx::query("CREATE TRIGGER fail_hook_outbox BEFORE INSERT ON memos_dream_hook_outbox BEGIN SELECT RAISE(ABORT,'outbox failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .commit_dream_outputs(&access, "cube", vec![], &[], "hook-task", 0)
                .await
                .is_err()
        );
        assert!(
            store
                .claim_dream_hooks(&access, "cube", 10)
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .current_dream_run(&access, "owner", "cube")
                .await
                .unwrap()
                .as_deref(),
            Some("hook-task")
        );
        sqlx::query("DROP TRIGGER fail_hook_outbox")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .commit_dream_outputs(&access, "cube", vec![], &[], "hook-task", 0)
            .await
            .unwrap();
        assert!(
            store
                .pending_dream_hook_scopes(&access, None, 10)
                .await
                .is_err()
        );
        let mut system = MemoryAccessContext::system();
        assert_eq!(
            store
                .pending_dream_hook_scopes(&system, None, 10)
                .await
                .unwrap(),
            vec![("workspace".into(), "owner".into(), "cube".into())]
        );
        assert!(
            store
                .pending_dream_hook_scopes(&system, Some(&[]), 10)
                .await
                .unwrap()
                .is_empty()
        );
        system.allow_cross_workspace = false;
        system.workspace_id = "other".into();
        assert!(
            store
                .pending_dream_hook_scopes(&system, None, 10)
                .await
                .unwrap()
                .is_empty()
        );
        system.workspace_id = "workspace".into();
        system.user_id = Some("other".into());
        assert!(
            store
                .pending_dream_hook_scopes(&system, None, 10)
                .await
                .unwrap()
                .is_empty()
        );
        system.user_id = Some("owner".into());
        assert_eq!(
            store
                .pending_dream_hook_scopes(&system, Some(&["cube".into()]), 10)
                .await
                .unwrap()
                .len(),
            1
        );
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let first = store
            .claim_dream_hooks(&access, "cube", 10)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.results, results);
        assert_eq!(first.task_id, "hook-task");
        assert!(
            store
                .pending_dream_hook_scopes(&system, None, 10)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .claim_dream_hooks(&access, "cube", 10)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !store
                .finish_dream_hooks(&access, "cube", "hook-task", "wrong", None, 10)
                .await
                .unwrap()
        );
        assert!(
            store
                .finish_dream_hooks(
                    &access,
                    "cube",
                    "hook-task",
                    &first.token,
                    Some("retry"),
                    10
                )
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_dream_hooks(&access, "cube", 39)
                .await
                .unwrap()
                .is_none()
        );
        let second = store
            .claim_dream_hooks(&access, "cube", 40)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.results, results);
        let third = store
            .claim_dream_hooks(&access, "cube", 340)
            .await
            .unwrap()
            .unwrap();
        assert_ne!(third.token, second.token);
        assert!(
            !store
                .finish_dream_hooks(&access, "cube", "hook-task", &second.token, None, 340)
                .await
                .unwrap()
        );
        let mut foreign = access.clone();
        foreign.user_id = Some("foreign".into());
        assert!(
            store
                .claim_dream_hooks(&foreign, "cube", 341)
                .await
                .is_err()
        );
        assert!(
            store
                .finish_dream_hooks(&access, "cube", "hook-task", &third.token, None, 341)
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_dream_hooks(&access, "cube", 1000)
                .await
                .unwrap()
                .is_none()
        );
    }
}

impl SqliteMemoryStore {
    /// Trusted server maintenance discovery; delivery rechecks each user's ACL.
    pub async fn pending_dream_hook_scopes(
        &self,
        access: &MemoryAccessContext,
        cubes: Option<&[String]>,
        now: i64,
    ) -> DatabaseResult<Vec<(String, String, String)>> {
        if !access.system {
            return Err(DatabaseError::InvalidInput(
                "Dream maintenance discovery requires system context".into(),
            ));
        }
        let cubes = cubes
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| DatabaseError::InvalidInput(e.to_string()))?;
        sqlx::query_as("SELECT o.workspace,o.user_id,o.cube_id FROM memos_dream_hook_outbox o JOIN memos_cubes c ON c.workspace=o.workspace AND c.cube_id=o.cube_id AND c.is_active=1 JOIN memos_users u ON u.workspace=o.workspace AND u.user_id=o.user_id AND u.is_active=1 WHERE o.lease_until<=? AND (? OR o.workspace=?) AND (? IS NULL OR o.user_id=?) AND (? IS NULL OR o.cube_id IN (SELECT value FROM json_each(?))) AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=o.workspace AND a.cube_id=o.cube_id AND a.user_id=o.user_id)) GROUP BY o.workspace,o.user_id,o.cube_id ORDER BY MIN(o.lease_until),o.workspace,o.user_id,o.cube_id LIMIT 100")
            .bind(now).bind(access.allow_cross_workspace).bind(&access.workspace_id).bind(&access.user_id).bind(&access.user_id).bind(&cubes).bind(&cubes)
            .fetch_all(&self.pool).await.map_err(DatabaseError::Sqlite)
    }

    pub async fn claim_dream_hooks(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        now: i64,
    ) -> DatabaseResult<Option<DreamHookDelivery>> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Dream requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let row: Option<(String,String)> = sqlx::query_as("SELECT task_id,payload FROM memos_dream_hook_outbox WHERE workspace=? AND user_id=? AND cube_id=? AND lease_until<=? ORDER BY task_id LIMIT 1")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(now).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let Some((task_id, payload)) = row else {
            return Ok(None);
        };
        let results = serde_json::from_str(&payload)
            .map_err(|_| DatabaseError::InvalidInput("corrupt Dream hook batch".into()))?;
        let token = uuid::Uuid::new_v4().to_string();
        sqlx::query("UPDATE memos_dream_hook_outbox SET lease_token=?,lease_until=?,attempts=attempts+1 WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&token).bind(now.saturating_add(300)).bind(&access.workspace_id).bind(user).bind(cube).bind(&task_id).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(Some(DreamHookDelivery {
            task_id,
            token,
            results,
        }))
    }

    pub async fn finish_dream_hooks(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        task: &str,
        token: &str,
        error: Option<&str>,
        now: i64,
    ) -> DatabaseResult<bool> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Dream requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let affected = if let Some(error) = error {
            sqlx::query("UPDATE memos_dream_hook_outbox SET lease_token=NULL,lease_until=?,last_error=? WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND lease_token=? AND lease_until>?")
                .bind(now.saturating_add(30)).bind(error).bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(token).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        } else {
            sqlx::query("DELETE FROM memos_dream_hook_outbox WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND lease_token=? AND lease_until>?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(token).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected()
        };
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(affected == 1)
    }
}
