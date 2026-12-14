//! MemoryManager.remove_and_refresh_memory over the canonical local graph.
use crate::{DatabaseError, DatabaseResult, MemoryAccessContext, sqlite_async::SqliteMemoryStore};
use std::collections::BTreeMap;

#[derive(Debug, Default, serde::Serialize)]
pub struct RetentionResult {
    pub counts_before: BTreeMap<String, u64>,
    pub counts_after: BTreeMap<String, u64>,
    pub removed_ids: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MemoryEntry, MemoryScope, MemoryStore};
    #[tokio::test]
    async fn retention_keeps_newest_detaches_graph_and_queues_vector_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("retention.sqlite"))
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("retention").unwrap();
        store.ensure_session(&session, dir.path()).await.unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("root".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let make = |key: &str, updated: i64, owner: &str, cube: &str, kind: &str| {
            let mut entry = MemoryEntry::new(
                session.clone(),
                MemoryScope::Project,
                key.into(),
                key.into(),
            )
            .with_ownership("workspace", Some(owner.into()), None);
            entry.created_at = 1;
            entry.updated_at = updated;
            entry.metadata = serde_json::json!({"memory_type":kind,"mem_cube_id":cube});
            entry
        };
        let old = make("old", 2, "root", "cube", "WorkingMemory");
        let newest = make("new", 5, "root", "cube", "WorkingMemory");
        let foreign = make("foreign", 1, "alice", "cube", "WorkingMemory");
        let other_cube = make("other-cube", 1, "root", "other", "WorkingMemory");
        let long = make("long", 1, "root", "cube", "LongTermMemory");
        let mut private = make("private-agent", 1, "root", "cube", "WorkingMemory");
        private.scope = MemoryScope::Agent;
        private.owner_agent_id = Some("another-agent".into());
        for entry in [&old, &newest, &foreign, &other_cube, &long, &private] {
            store.save_memory(entry.clone()).await.unwrap();
        }
        store
            .add_memory_edge(&access, &old.id, &newest.id, "RELATED")
            .await
            .unwrap();
        let result = store
            .remove_and_refresh_memories(
                &access,
                "root",
                "cube",
                &[("WorkingMemory".into(), 1)].into(),
            )
            .await
            .unwrap();
        assert_eq!(result.removed_ids, vec![old.id.clone()]);
        assert_eq!(result.counts_before["WorkingMemory"], 2);
        assert_eq!(result.counts_after["WorkingMemory"], 1);
        let all: Vec<String> = sqlx::query_scalar("SELECT id FROM memories")
            .fetch_all(&store.pool)
            .await
            .unwrap();
        for id in [
            &newest.id,
            &foreign.id,
            &other_cube.id,
            &long.id,
            &private.id,
        ] {
            assert!(all.contains(id));
        }
        assert!(!all.contains(&old.id));
        let edges: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memory_edges")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(edges, 0);
        let revision: i64 =
            sqlx::query_scalar("SELECT revision FROM memory_vector_jobs WHERE memory_id=?")
                .bind(&old.id)
                .fetch_one(&store.pool)
                .await
                .unwrap();
        assert!(revision >= 2);
        let repeated = store
            .remove_and_refresh_memories(
                &access,
                "root",
                "cube",
                &[("WorkingMemory".into(), 1)].into(),
            )
            .await
            .unwrap();
        assert!(repeated.removed_ids.is_empty());
        assert!(
            store
                .remove_and_refresh_memories(
                    &access,
                    "root",
                    "missing",
                    &[("WorkingMemory".into(), 0)].into()
                )
                .await
                .is_err()
        );
        let invalid = [("WorkingMemory".into(), 0), ("".into(), 1)].into();
        assert!(
            store
                .remove_and_refresh_memories(&access, "root", "cube", &invalid)
                .await
                .is_err()
        );
        assert!(store.read_memory(&session, "new").await.unwrap().is_some());
        let zero = store
            .remove_and_refresh_memories(
                &access,
                "root",
                "cube",
                &[("WorkingMemory".into(), 0)].into(),
            )
            .await
            .unwrap();
        assert_eq!(zero.removed_ids, vec![newest.id]);
    }
}
pub fn default_limits() -> BTreeMap<String, u64> {
    [
        ("WorkingMemory", 20),
        ("LongTermMemory", 1500),
        ("RawFileMemory", 1500),
        ("UserMemory", 480),
    ]
    .into_iter()
    .map(|(kind, limit)| (kind.into(), limit))
    .collect()
}
impl SqliteMemoryStore {
    /// Keep the newest updated nodes per type, scoped to the original task's user
    /// and cube. Selection, authorization, graph detachment and vector deletion
    /// outbox triggers share a writer transaction, so concurrent inserts cannot
    /// invalidate the selected capacity snapshot.
    pub async fn remove_and_refresh_memories(
        &self,
        access: &MemoryAccessContext,
        user: &str,
        cube: &str,
        limits: &BTreeMap<String, u64>,
    ) -> DatabaseResult<RetentionResult> {
        if limits.len() > 32
            || limits
                .iter()
                .any(|(kind, limit)| kind.trim().is_empty() || *limit > i64::MAX as u64)
        {
            return Err(DatabaseError::InvalidInput(
                "invalid memory capacity limits".into(),
            ));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let now = chrono::Utc::now().timestamp();
        let counts:Vec<(String,i64)>=sqlx::query_as("SELECT json_extract(metadata_json,'$.memory_type'),COUNT(*) FROM memories WHERE workspace_id=? AND owner_user_id=? AND json_extract(metadata_json,'$.mem_cube_id')=? AND (? OR ((owner_agent_id IS NULL OR owner_agent_id=?) AND (scope!='agent' OR owner_agent_id IS NOT NULL) AND (scope!='session' OR thread_id=?))) AND deleted_at IS NULL AND (expires_at IS NULL OR expires_at=0 OR expires_at>?) AND json_type(metadata_json,'$.memory_type')='text' GROUP BY json_extract(metadata_json,'$.memory_type')")
            .bind(&access.workspace_id).bind(user).bind(cube).bind(access.system).bind(&access.agent_id).bind(&access.session_id).bind(now).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut result = RetentionResult::default();
        for (kind, count) in counts {
            result.counts_before.insert(kind, count as u64);
        }
        result.counts_after = result.counts_before.clone();
        for (kind, limit) in limits {
            let count = result.counts_before.get(kind).copied().unwrap_or(0);
            // Upstream calls cleanup at 80% capacity but removes only excess.
            let threshold = ((*limit as u128) * 4 / 5) as u64;
            if count < threshold || count <= *limit {
                continue;
            }
            let ids:Vec<String>=sqlx::query_scalar("SELECT id FROM memories WHERE workspace_id=? AND owner_user_id=? AND json_extract(metadata_json,'$.mem_cube_id')=? AND (? OR ((owner_agent_id IS NULL OR owner_agent_id=?) AND (scope!='agent' OR owner_agent_id IS NOT NULL) AND (scope!='session' OR thread_id=?))) AND json_extract(metadata_json,'$.memory_type')=? AND deleted_at IS NULL AND (expires_at IS NULL OR expires_at=0 OR expires_at>?) ORDER BY updated_at DESC,id ASC LIMIT -1 OFFSET ?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(access.system).bind(&access.agent_id).bind(&access.session_id).bind(kind).bind(now).bind(*limit as i64).fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            for id in ids {
                // Canonical graph FKs detach edges; DELETE triggers queue vector
                // removal even when a previous vector job is in flight.
                sqlx::query("DELETE FROM memories WHERE id=?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await
                    .map_err(DatabaseError::Sqlite)?;
                result.removed_ids.push(id);
            }
            result.counts_after.insert(kind.clone(), *limit);
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(result)
    }
}
