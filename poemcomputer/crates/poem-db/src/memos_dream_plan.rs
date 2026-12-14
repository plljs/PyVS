//! Durable, immutable Dream output plans. Model work finishes before staging;
//! replay still goes through canonical source/ACL and run ownership fencing.
use crate::{
    DatabaseError, DatabaseResult, MemoryAccessContext, MemoryEntry,
    sqlite_async::SqliteMemoryStore,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DreamCommitPlan {
    pub through_sequence: i64,
    pub writes: Vec<MemoryEntry>,
    pub sources: Vec<MemoryEntry>,
    #[serde(default)]
    pub hook_results: Option<Vec<serde_json::Value>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn remote_dream_receipt_ack_is_atomic_and_survives_lease_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("remote-dream").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        store
            .record_dream_signal(&access, "owner", "cube", "remote-source")
            .await
            .unwrap();
        let signals = store
            .claim_dream_run(&access, "owner", "cube", "local-first")
            .await
            .unwrap()
            .unwrap();
        let through = signals.last().unwrap().0;
        let hooks = Some(vec![serde_json::json!({"cluster_id":"remote"})]);
        let remote = serde_json::json!({"task_id":"graph-stable","backend_identity":"namespace","plan":{"nodes":[{"id":"remote-output"}],"hook_results":hooks}});
        store
            .stage_remote_dream_plan(
                &access,
                "cube",
                "local-first",
                through,
                &remote,
                hooks.clone(),
            )
            .await
            .unwrap();
        store
            .record_dream_signal(&access, "owner", "cube", "later-source")
            .await
            .unwrap();
        let receipt =
            serde_json::json!({"task_id":"graph-stable","written_nodes":1,"plan":remote["plan"]});
        let mut wrong = receipt.clone();
        wrong["task_id"] = "different-task".into();
        assert!(
            store
                .commit_remote_dream_outputs(&access, "cube", "local-first", through, &wrong)
                .await
                .is_err()
        );
        sqlx::query("CREATE TRIGGER fail_remote_ack BEFORE INSERT ON memos_dream_receipts BEGIN SELECT RAISE(ABORT,'ACK failure'); END")
            .execute(&store.pool).await.unwrap();
        assert!(
            store
                .commit_remote_dream_outputs(&access, "cube", "local-first", through, &receipt)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .dream_signal_snapshot(&access, "owner", "cube")
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(
            store
                .claim_dream_hooks(&access, "cube", chrono::Utc::now().timestamp())
                .await
                .unwrap()
                .is_none()
        );
        sqlx::query("DROP TRIGGER fail_remote_ack")
            .execute(&store.pool)
            .await
            .unwrap();
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        store
            .claim_dream_run_replacing(
                &access,
                "owner",
                "cube",
                "local-recovered",
                Some("local-first"),
            )
            .await
            .unwrap()
            .unwrap();
        let recovered = store
            .remote_dream_plan(&access, "cube", "local-recovered")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(recovered["remote_dream"], remote);
        assert!(
            store
                .commit_remote_dream_outputs(&access, "cube", "local-first", through, &receipt)
                .await
                .is_err()
        );
        store
            .commit_remote_dream_outputs(&access, "cube", "local-recovered", through, &receipt)
            .await
            .unwrap();
        store
            .commit_remote_dream_outputs(&access, "cube", "local-recovered", through, &receipt)
            .await
            .unwrap();
        let remaining = store
            .dream_signal_snapshot(&access, "owner", "cube")
            .await
            .unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].1, "later-source");
        let delivery = store
            .claim_dream_hooks(&access, "cube", chrono::Utc::now().timestamp())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(delivery.results, hooks.unwrap());
        assert!(
            store
                .get_memories_by_ids_in_cube(
                    &access,
                    "cube",
                    &["remote-output".into(), "remote-source".into()]
                )
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn plans_survive_reopen_transfer_ownership_and_fence_changed_sources() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("dream.sqlite");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let session = poem_protocol::SessionId::new("dream-plan").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        store
            .ensure_session(&session, std::path::Path::new("."))
            .await
            .unwrap();
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let mut source = MemoryEntry::new(
            session.clone(),
            crate::MemoryScope::Project,
            "source".into(),
            "original".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None);
        source.metadata["mem_cube_id"] = "cube".into();
        let source = store
            .save_memories_in_cube_with_dream_signals(
                &access,
                "cube",
                vec![source.clone()],
                &[source.id.clone()],
            )
            .await
            .unwrap()
            .remove(0);
        let snapshot = store
            .claim_dream_run(&access, "owner", "cube", "old")
            .await
            .unwrap()
            .unwrap();
        let mut output = MemoryEntry::new(
            session,
            crate::MemoryScope::Project,
            "insight".into(),
            "generated".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None);
        output.metadata["mem_cube_id"] = "cube".into();
        let plan = DreamCommitPlan {
            through_sequence: snapshot[0].0,
            writes: vec![output.clone()],
            sources: vec![source.clone()],
            hook_results: None,
        };
        store
            .stage_dream_plan(&access, "cube", "old", &plan)
            .await
            .unwrap();
        let mut changed = plan.clone();
        changed.writes[0].value = "tampered".into();
        assert!(
            store
                .stage_dream_plan(&access, "cube", "old", &changed)
                .await
                .is_err()
        );
        assert!(
            store
                .commit_dream_outputs(
                    &access,
                    "cube",
                    changed.writes,
                    &plan.sources,
                    "old",
                    plan.through_sequence
                )
                .await
                .is_err()
        );
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        store
            .record_dream_signal(&access, "owner", "cube", &source.id)
            .await
            .unwrap();
        store
            .claim_dream_run_replacing(&access, "owner", "cube", "replacement", Some("old"))
            .await
            .unwrap()
            .unwrap();
        assert!(
            store
                .dream_plan(&access, "cube", "old")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .dream_plan(&access, "cube", "replacement")
                .await
                .unwrap(),
            Some(plan.clone())
        );
        assert!(
            store
                .stage_dream_plan(&access, "cube", "old", &plan)
                .await
                .is_err()
        );
        let mut modified = source.clone();
        modified.value = "source changed".into();
        store
            .save_memories_in_cube(&access, "cube", vec![modified])
            .await
            .unwrap();
        assert!(
            store
                .commit_dream_outputs(
                    &access,
                    "cube",
                    plan.writes.clone(),
                    &plan.sources,
                    "replacement",
                    plan.through_sequence
                )
                .await
                .is_err()
        );
        assert!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[output.id.clone()])
                .await
                .unwrap()
                .is_empty()
        );
        store
            .save_memories_in_cube(&access, "cube", vec![source.clone()])
            .await
            .unwrap();
        // Updating a source also updates timestamps; obtain its new canonical snapshot
        // only for a new plan, never silently refresh the staged model inputs.
        assert!(
            store
                .dream_plan(&access, "cube", "replacement")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .fail_dream_run(&access, "owner", "cube", "replacement", "stale inputs")
                .await
                .unwrap()
        );
        store
            .claim_dream_run(&access, "owner", "cube", "fresh")
            .await
            .unwrap()
            .unwrap();
        assert!(
            store
                .dream_plan(&access, "cube", "fresh")
                .await
                .unwrap()
                .is_none()
        );
        let current = store
            .get_memories_by_ids_in_cube(&access, "cube", &[source.id])
            .await
            .unwrap()
            .remove(0);
        let fresh = DreamCommitPlan {
            sources: vec![current],
            ..plan
        };
        store
            .stage_dream_plan(&access, "cube", "fresh", &fresh)
            .await
            .unwrap();
        store
            .commit_dream_outputs(
                &access,
                "cube",
                fresh.writes.clone(),
                &fresh.sources,
                "fresh",
                fresh.through_sequence,
            )
            .await
            .unwrap();
        assert!(
            store
                .dream_plan(&access, "cube", "fresh")
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[output.id])
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .dream_signal_snapshot(&access, "owner", "cube")
                .await
                .unwrap()
                .len(),
            1
        );
    }
}

impl SqliteMemoryStore {
    /// Persist the remote task identity before executing a graph mutation. The
    /// existing recovery CAS transfers this exact payload to the replacement
    /// local lease task; its remote task ID and chosen graph plan stay fixed.
    pub async fn stage_remote_dream_plan(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        task: &str,
        through: i64,
        remote: &serde_json::Value,
        hook_results: Option<Vec<serde_json::Value>>,
    ) -> DatabaseResult<()> {
        if through < 0
            || !remote["task_id"]
                .as_str()
                .is_some_and(|id| !id.trim().is_empty())
            || !remote["backend_identity"].is_string()
            || !remote["plan"].is_object()
            || remote["plan"]["hook_results"] != serde_json::json!(hook_results)
        {
            return Err(DatabaseError::InvalidInput(
                "invalid remote Dream plan".into(),
            ));
        }
        let payload = serde_json::json!({"through_sequence":through,"writes":[],"sources":[],"hook_results":hook_results,"remote_dream":remote});
        let text = serde_json::to_string(&payload)
            .map_err(|error| DatabaseError::InvalidInput(error.to_string()))?;
        if text.len() > 16 * 1024 * 1024 {
            return Err(DatabaseError::InvalidInput(
                "remote Dream plan too large".into(),
            ));
        }
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Dream requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        if !Self::dream_run_is_live(
            &mut tx,
            access,
            user,
            cube,
            task,
            chrono::Utc::now().timestamp(),
        )
        .await?
        {
            return Err(DatabaseError::InvalidInput(
                "remote Dream plan requires live run ownership".into(),
            ));
        }
        sqlx::query("INSERT INTO memos_dream_plans(workspace,user_id,cube_id,task_id,payload) VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(&text).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let stored: String = sqlx::query_scalar("SELECT payload FROM memos_dream_plans WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let stored: serde_json::Value = serde_json::from_str(&stored)
            .map_err(|_| DatabaseError::InvalidInput("corrupt remote Dream plan".into()))?;
        if stored != payload {
            return Err(DatabaseError::InvalidInput(
                "remote Dream plan is immutable".into(),
            ));
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }

    pub async fn remote_dream_plan(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        task: &str,
    ) -> DatabaseResult<Option<serde_json::Value>> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Dream requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let payload: Option<String> = sqlx::query_scalar("SELECT p.payload FROM memos_dream_plans p JOIN memos_dream_runs r USING(workspace,user_id,cube_id,task_id) WHERE p.workspace=? AND p.user_id=? AND p.cube_id=? AND p.task_id=? AND json_type(p.payload,'$.remote_dream')='object'")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        payload
            .map(|payload| {
                serde_json::from_str(&payload)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt remote Dream plan".into()))
            })
            .transpose()
    }

    /// After the remote graph returns its atomic task receipt, settle only the
    /// local coordinator. No graph source/output is written to SQLite memories.
    /// An ACK failure retains the remote plan; retry replays the same graph task.
    pub async fn commit_remote_dream_outputs(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        task: &str,
        through: i64,
        receipt: &serde_json::Value,
    ) -> DatabaseResult<()> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Dream requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let committed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_dream_receipts WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if committed != 0 {
            return Ok(());
        }
        let now = chrono::Utc::now().timestamp();
        if !Self::dream_run_is_live(&mut tx, access, user, cube, task, now).await? {
            return Err(DatabaseError::InvalidInput(
                "remote Dream ACK requires live run ownership".into(),
            ));
        }
        let staged: String = sqlx::query_scalar("SELECT payload FROM memos_dream_plans WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let staged: serde_json::Value = serde_json::from_str(&staged)
            .map_err(|_| DatabaseError::InvalidInput("corrupt remote Dream plan".into()))?;
        let remote = &staged["remote_dream"];
        let nodes = remote["plan"]["nodes"]
            .as_array()
            .ok_or_else(|| DatabaseError::InvalidInput("remote Dream plan nodes missing".into()))?;
        if staged["through_sequence"].as_i64() != Some(through)
            || through < 0
            || receipt["task_id"] != remote["task_id"]
            || receipt["plan"] != remote["plan"]
            || receipt["written_nodes"].as_u64() != Some(nodes.len() as u64)
        {
            return Err(DatabaseError::InvalidInput(
                "remote Dream receipt differs from staged plan".into(),
            ));
        }
        let ids = nodes
            .iter()
            .map(|node| {
                node["id"]
                    .as_str()
                    .ok_or_else(|| DatabaseError::InvalidInput("remote output ID missing".into()))
            })
            .collect::<DatabaseResult<Vec<_>>>()?;
        Self::change_task_status_in_transaction(&mut tx,access,user,task,serde_json::json!({"status":"completed","task_type":"mem_dream","mem_cube_id":cube,"completed_at":chrono::DateTime::from_timestamp(now,0).unwrap().to_rfc3339(),"error":null,"failed_at":null,"backend":"remote_graph"}),false,false,now).await?;
        sqlx::query("INSERT INTO memos_dream_receipts(workspace,user_id,cube_id,task_id,through_sequence,output_ids) VALUES(?,?,?,?,?,?)")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(through).bind(serde_json::to_string(&ids).map_err(|error|DatabaseError::InvalidInput(error.to_string()))?).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("INSERT INTO memos_dream_hook_outbox(workspace,user_id,cube_id,task_id,payload) SELECT workspace,user_id,cube_id,task_id,json_extract(payload,'$.hook_results') FROM memos_dream_plans WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND json_type(payload,'$.hook_results')='array'")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        sqlx::query("DELETE FROM memos_dream_signals WHERE workspace=? AND user_id=? AND cube_id=? AND sequence<=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(through).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        for table in [
            "memos_dream_runs",
            "memos_dream_leases",
            "memos_dream_retries",
            "memos_dream_plans",
        ] {
            sqlx::query(&format!(
                "DELETE FROM {table} WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?"
            ))
            .bind(&access.workspace_id)
            .bind(user)
            .bind(cube)
            .bind(task)
            .execute(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }

    pub async fn stage_dream_plan(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        task: &str,
        plan: &DreamCommitPlan,
    ) -> DatabaseResult<()> {
        if plan.through_sequence < 0 || plan.writes.len() > 10000 || plan.sources.len() > 10000 {
            return Err(DatabaseError::InvalidInput(
                "invalid Dream plan bounds".into(),
            ));
        }
        for entry in plan.writes.iter().chain(&plan.sources) {
            entry.validate().map_err(DatabaseError::InvalidInput)?;
            if !entry.is_authorized_for(access)
                || entry.metadata["mem_cube_id"].as_str() != Some(cube)
            {
                return Err(DatabaseError::InvalidInput(
                    "Dream plan outside authorized Cube".into(),
                ));
            }
        }
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Dream requires user".into()))?;
        let payload =
            serde_json::to_string(plan).map_err(|e| DatabaseError::InvalidInput(e.to_string()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        if !Self::dream_run_is_live(
            &mut tx,
            access,
            user,
            cube,
            task,
            chrono::Utc::now().timestamp(),
        )
        .await?
        {
            return Err(DatabaseError::InvalidInput(
                "Dream plan requires live run ownership".into(),
            ));
        }
        sqlx::query("INSERT INTO memos_dream_plans(workspace,user_id,cube_id,task_id,payload) VALUES(?,?,?,?,?) ON CONFLICT DO NOTHING")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(&payload).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let stored: String = sqlx::query_scalar("SELECT payload FROM memos_dream_plans WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let original: DreamCommitPlan = serde_json::from_str(&stored)
            .map_err(|_| DatabaseError::InvalidInput("corrupt Dream plan".into()))?;
        if &original != plan {
            return Err(DatabaseError::InvalidInput(
                "Dream plan is immutable".into(),
            ));
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }

    pub async fn dream_plan(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        task: &str,
    ) -> DatabaseResult<Option<DreamCommitPlan>> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Dream requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let payload: Option<String> = sqlx::query_scalar("SELECT p.payload FROM memos_dream_plans p JOIN memos_dream_runs r USING(workspace,user_id,cube_id,task_id) WHERE p.workspace=? AND p.user_id=? AND p.cube_id=? AND p.task_id=?")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        payload
            .map(|p| {
                serde_json::from_str(&p)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt Dream plan".into()))
            })
            .transpose()
    }
}
