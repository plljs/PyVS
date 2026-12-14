//! Transactional cube-scoped writes. The generic native store's session/key
//! upsert is intentionally not used for multi-cube API operations.
use crate::sqlite_async::{
    MemoryRow, SqliteMemoryStore, begin_write_transaction, validate_memory_import,
};
use crate::{
    DatabaseError, DatabaseResult, MemoryAccessContext, MemoryEntry, MemoryExportBundle,
    MemoryImportPolicy, MemoryStore,
};
use sqlx::{Sqlite, Transaction};

fn denied() -> DatabaseError {
    DatabaseError::InvalidInput("memory not found or outside the requested cube".into())
}

pub fn in_cube(entry: &MemoryEntry, access: &MemoryAccessContext, cube: &str) -> bool {
    entry.workspace_id == access.workspace_id
        && entry.metadata["mem_cube_id"].as_str() == Some(cube)
        && entry.is_acl_authorized_for(access)
}

#[derive(Clone, Copy, PartialEq)]
enum WriteMode {
    Upsert,
    Update,
    Import,
}

impl SqliteMemoryStore {
    /// Indexed ID lookup with SQL workspace/cube restriction and canonical ACL checks.
    pub async fn get_memories_by_ids_in_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        ids: &[String],
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        if ids.len() > 10000 {
            return Err(DatabaseError::InvalidInput("too many memory IDs".into()));
        }
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let mut tx = self.pool.begin().await.map_err(DatabaseError::Sqlite)?;
        let mut found = std::collections::HashMap::new();
        for batch in ids.chunks(900) {
            let mut query =
                sqlx::QueryBuilder::<Sqlite>::new("SELECT * FROM memories WHERE workspace_id=");
            query
                .push_bind(&access.workspace_id)
                .push(" AND json_extract(metadata_json,'$.mem_cube_id')=")
                .push_bind(cube)
                .push(" AND id IN (");
            let mut separated = query.separated(",");
            for id in batch {
                separated.push_bind(id);
            }
            separated.push_unseparated(")");
            let rows = query
                .build_query_as::<MemoryRow>()
                .fetch_all(&mut *tx)
                .await
                .map_err(DatabaseError::Sqlite)?;
            for row in rows {
                let entry = row.try_into_memory()?;
                if entry.is_authorized_for(access) && in_cube(&entry, access, cube) {
                    found.insert(entry.id.clone(), entry);
                }
            }
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
    }

    pub async fn save_memories_in_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        entries: Vec<MemoryEntry>,
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        self.write_cube_batch(access, cube, entries, WriteMode::Upsert)
            .await
    }
    /// Publish selected saved IDs as Dream signals in the memory transaction.
    /// Logical upserts may reuse an older ID; signals use the resolved ID.
    pub async fn save_memories_in_cube_with_dream_signals(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        entries: Vec<MemoryEntry>,
        dream_ids: &[String],
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        self.write_cube_batch_guarded(
            access,
            cube,
            entries,
            WriteMode::Upsert,
            None,
            dream_ids,
            None,
        )
        .await
    }

    /// Commit model-derived records only while every source remains identical
    /// and readable. Source checks and writes share the SQLite write transaction.
    pub async fn save_memories_in_cube_from_sources(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        entries: Vec<MemoryEntry>,
        sources: &[MemoryEntry],
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        self.write_cube_batch_guarded(
            access,
            cube,
            entries,
            WriteMode::Upsert,
            Some(sources),
            &[],
            None,
        )
        .await
    }
    pub async fn commit_dream_outputs(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        entries: Vec<MemoryEntry>,
        sources: &[MemoryEntry],
        task: &str,
        through: i64,
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        if task.trim().is_empty() || through < 0 {
            return Err(DatabaseError::InvalidInput(
                "invalid Dream commit identity".into(),
            ));
        }
        self.write_cube_batch_guarded(
            access,
            cube,
            entries,
            WriteMode::Upsert,
            Some(sources),
            &[],
            Some((task, through)),
        )
        .await
    }

    pub async fn update_memory_in_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        entry: MemoryEntry,
    ) -> DatabaseResult<MemoryEntry> {
        self.write_cube_batch(access, cube, vec![entry], WriteMode::Update)
            .await?
            .pop()
            .ok_or_else(denied)
    }

    pub async fn export_cube_memories(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
    ) -> DatabaseResult<MemoryExportBundle> {
        let mut bundle = self.export_memories(access).await?;
        bundle.entries.retain(|entry| in_cube(entry, access, cube));
        Ok(bundle)
    }

    pub async fn import_cube_memories(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        bundle: MemoryExportBundle,
        policy: MemoryImportPolicy,
    ) -> DatabaseResult<u64> {
        let mut entries = validate_memory_import(access, bundle, policy)?;
        for entry in &mut entries {
            if policy == MemoryImportPolicy::RemapToCurrentWorkspace {
                entry.metadata["mem_cube_id"] = cube.into();
            }
        }
        Ok(self
            .write_cube_batch(access, cube, entries, WriteMode::Import)
            .await?
            .len() as u64)
    }

    async fn write_cube_batch(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        entries: Vec<MemoryEntry>,
        mode: WriteMode,
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        self.write_cube_batch_guarded(access, cube, entries, mode, None, &[], None)
            .await
    }

    async fn write_cube_batch_guarded(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        entries: Vec<MemoryEntry>,
        mode: WriteMode,
        sources: Option<&[MemoryEntry]>,
        dream_ids: &[String],
        dream_run: Option<(&str, i64)>,
    ) -> DatabaseResult<Vec<MemoryEntry>> {
        if cube.trim().is_empty() {
            return Err(denied());
        }
        let mut ids = std::collections::HashSet::new();
        let mut keys = std::collections::HashSet::new();
        for entry in &entries {
            entry.validate().map_err(DatabaseError::InvalidInput)?;
            if !in_cube(entry, access, cube)
                || !ids.insert(entry.id.clone())
                || !keys.insert((entry.thread_id.clone(), entry.key.clone()))
            {
                return Err(denied());
            }
        }
        if dream_ids.iter().any(|id| !ids.contains(id)) {
            return Err(DatabaseError::InvalidInput(
                "Dream signal is not part of the memory batch".into(),
            ));
        }
        let mut tx = begin_write_transaction(&self.pool).await?;
        if let Some((task, _)) = dream_run {
            let user = access.user_id.as_deref().ok_or_else(denied)?;
            Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
            let committed: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_dream_receipts WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            if committed > 0 {
                return Ok(Vec::new());
            }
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
                    "Dream commit requires live run ownership".into(),
                ));
            }
            let staged: Option<String> = sqlx::query_scalar("SELECT payload FROM memos_dream_plans WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            if let Some(staged) = staged {
                let payload: serde_json::Value = serde_json::from_str(&staged)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt Dream plan".into()))?;
                if payload
                    .get("remote_dream")
                    .is_some_and(serde_json::Value::is_object)
                {
                    return Err(DatabaseError::InvalidInput(
                        "remote Dream plans require graph receipt settlement".into(),
                    ));
                }
                let plan: crate::memos_dream_plan::DreamCommitPlan = serde_json::from_str(&staged)
                    .map_err(|_| DatabaseError::InvalidInput("corrupt Dream plan".into()))?;
                if plan.writes != entries
                    || plan.sources.as_slice() != sources.unwrap_or_default()
                    || Some(plan.through_sequence) != dream_run.map(|(_, through)| through)
                {
                    return Err(DatabaseError::InvalidInput(
                        "Dream commit differs from staged plan".into(),
                    ));
                }
            }
        }
        if !dream_ids.is_empty() {
            Self::authorize_scheduler_cube(
                &mut tx,
                access,
                access.user_id.as_deref().ok_or_else(denied)?,
                cube,
            )
            .await?;
        }
        if let Some(sources) = sources {
            // Model calls can outlive user/Cube grants. Read the registry under the
            // same write lock as source versions and derived inserts.
            let authorized: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_cubes c JOIN memos_users u ON u.workspace=c.workspace WHERE c.workspace=? AND c.cube_id=? AND c.is_active=1 AND u.user_id=? AND u.is_active=1 AND (? OR u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=c.workspace AND a.cube_id=c.cube_id AND a.user_id=u.user_id))")
            .bind(&access.workspace_id).bind(cube).bind(access.user_id.as_deref().unwrap_or(""))
            .bind(access.system).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            if authorized == 0 {
                return Err(denied());
            }
            if sources.len() > 10000 {
                return Err(DatabaseError::InvalidInput(
                    "too many source snapshots".into(),
                ));
            }
            for source in sources {
                let current = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
                    .bind(&source.id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(DatabaseError::Sqlite)?
                    .map(MemoryRow::try_into_memory)
                    .transpose()?;
                if current.as_ref() != Some(source)
                    || !source.is_authorized_for(access)
                    || !in_cube(source, access, cube)
                {
                    return Err(DatabaseError::InvalidInput(
                        "source memory changed or is no longer authorized".into(),
                    ));
                }
            }
        }
        let mut saved = Vec::new();
        for mut entry in entries {
            let intent_memory = entry.id.clone();
            let signal_dream = dream_ids.contains(&entry.id);
            let by_id = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE id=?")
                .bind(&entry.id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(DatabaseError::Sqlite)?
                .map(MemoryRow::try_into_memory)
                .transpose()?;
            if by_id.as_ref().is_some_and(|old| {
                !in_cube(old, access, cube)
                    || old.thread_id != entry.thread_id
                    || old.key != entry.key
                    || old.owner_user_id != entry.owner_user_id
                    || old.owner_agent_id != entry.owner_agent_id
            }) {
                return Err(denied());
            }
            let rows = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE thread_id=? AND key=? AND workspace_id=? AND json_extract(metadata_json,'$.mem_cube_id')=? ORDER BY id")
                .bind(entry.thread_id.as_str()).bind(&entry.key).bind(&access.workspace_id).bind(cube)
                .fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            let logical = rows
                .into_iter()
                .map(MemoryRow::try_into_memory)
                .collect::<DatabaseResult<Vec<_>>>()?;
            // Ownership is part of the logical key; never take over another actor's row.
            let logical = logical.into_iter().find(|old| {
                old.owner_user_id == entry.owner_user_id
                    && old.owner_agent_id == entry.owner_agent_id
            });
            if let (Some(a), Some(b)) = (&by_id, &logical) {
                if a.id != b.id {
                    return Err(denied());
                }
            }
            let old = by_id.or(logical);
            if mode == WriteMode::Update
                && old
                    .as_ref()
                    .is_none_or(|old| old.id != entry.id || !old.is_authorized_for(access))
            {
                return Err(denied());
            }
            if let Some(old) = old {
                if !in_cube(&old, access, cube) {
                    return Err(denied());
                }
                if mode != WriteMode::Import {
                    if !old.is_recallable() {
                        return Err(denied());
                    }
                    entry.id = old.id;
                    entry.created_at = old.created_at;
                    entry.updated_at = chrono::Utc::now().timestamp().max(old.updated_at);
                    entry.owner_user_id = old.owner_user_id;
                    entry.owner_agent_id = old.owner_agent_id;
                    let mut metadata = old.metadata.as_object().cloned().unwrap_or_default();
                    metadata.extend(entry.metadata.as_object().cloned().unwrap_or_default());
                    entry.metadata = metadata.into();
                    entry.metadata["version"] =
                        old.metadata.get("version").cloned().unwrap_or(1.into());
                    entry.metadata["history"] = old
                        .metadata
                        .get("history")
                        .cloned()
                        .unwrap_or(serde_json::json!([]));
                    if entry.value != old.value {
                        let version = entry.metadata["version"].as_u64().unwrap_or(1);
                        entry.metadata["history"].as_array_mut().ok_or_else(denied)?.push(serde_json::json!({
                            "version":version,"memory":old.value,"update_type":"unrelated","created_at":chrono::Utc::now().to_rfc3339()}));
                        entry.metadata["version"] = version.saturating_add(1).into();
                    }
                } else if old.id != entry.id {
                    // Do not silently replace a different record with the same logical key.
                    return Err(denied());
                }
            }
            entry.validate().map_err(DatabaseError::InvalidInput)?;
            Self::receipt_skill_publications(&mut tx, access, &entry, &intent_memory).await?;
            persist(&mut tx, &entry).await?;
            if signal_dream {
                sqlx::query("INSERT INTO memos_dream_signals(workspace,user_id,cube_id,memory_id) VALUES(?,?,?,?) ON CONFLICT(workspace,user_id,cube_id,memory_id) DO UPDATE SET sequence=excluded.sequence")
                    .bind(&access.workspace_id).bind(access.user_id.as_deref().unwrap()).bind(cube).bind(&entry.id)
                    .execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            }
            saved.push(entry);
        }
        if let Some((task, through)) = dream_run {
            let user = access.user_id.as_deref().unwrap();
            let now = chrono::Utc::now().timestamp();
            Self::change_task_status_in_transaction(&mut tx, access, user, task,
                serde_json::json!({"status":"completed","task_type":"mem_dream","mem_cube_id":cube,"completed_at":chrono::DateTime::from_timestamp(now, 0).unwrap().to_rfc3339(),"error":null,"failed_at":null}), false, false, now).await?;
            let output_ids =
                serde_json::to_string(&saved.iter().map(|entry| &entry.id).collect::<Vec<_>>())
                    .map_err(|e| DatabaseError::InvalidInput(e.to_string()))?;
            sqlx::query("INSERT INTO memos_dream_receipts(workspace,user_id,cube_id,task_id,through_sequence,output_ids) VALUES(?,?,?,?,?,?)")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).bind(through).bind(output_ids).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("INSERT INTO memos_dream_hook_outbox(workspace,user_id,cube_id,task_id,payload) SELECT workspace,user_id,cube_id,task_id,json_extract(payload,'$.hook_results') FROM memos_dream_plans WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=? AND json_type(payload,'$.hook_results')='array'")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memos_dream_signals WHERE workspace=? AND user_id=? AND cube_id=? AND sequence<=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(through).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memos_dream_runs WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memos_dream_leases WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memos_dream_retries WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
            sqlx::query("DELETE FROM memos_dream_plans WHERE workspace=? AND user_id=? AND cube_id=? AND task_id=?")
                .bind(&access.workspace_id).bind(user).bind(cube).bind(task).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(saved)
    }

    pub async fn tombstone_memory_in_cube(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        thread: &poem_protocol::SessionId,
        key: &str,
        reason: &str,
    ) -> DatabaseResult<bool> {
        if reason.trim().is_empty() {
            return Err(DatabaseError::InvalidInput(
                "memory deletion reason cannot be empty".into(),
            ));
        }
        let mut tx = begin_write_transaction(&self.pool).await?;
        let rows = sqlx::query_as::<_, MemoryRow>("SELECT * FROM memories WHERE thread_id=? AND key=? AND workspace_id=? AND json_extract(metadata_json,'$.mem_cube_id')=?")
            .bind(thread.as_str()).bind(key).bind(&access.workspace_id).bind(cube)
            .fetch_all(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let mut changed = false;
        for row in rows {
            let mut entry = row.try_into_memory()?;
            if in_cube(&entry, access, cube) && entry.is_authorized_for(access) {
                let now = chrono::Utc::now().timestamp().max(entry.updated_at);
                entry.deleted_at = Some(now);
                entry.deleted_by = Some(
                    access
                        .agent_id
                        .as_ref()
                        .or(access.user_id.as_ref())
                        .cloned()
                        .unwrap_or("system".into()),
                );
                entry.deletion_reason = Some(reason.into());
                entry.updated_at = now;
                entry.metadata["status"] = "deleted".into();
                persist(&mut tx, &entry).await?;
                changed = true;
            }
        }
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(changed)
    }
}

async fn persist(tx: &mut Transaction<'_, Sqlite>, e: &MemoryEntry) -> DatabaseResult<()> {
    sqlx::query("INSERT INTO memories (id,thread_id,scope,key,value,metadata_json,created_at,updated_at,accessed_at,expires_at,source,workspace_id,owner_user_id,owner_agent_id,deleted_at,deleted_by,deletion_reason,embedding_model,embedding_version,embedding_dimension,embedding_normalized) VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET value=excluded.value,scope=excluded.scope,metadata_json=excluded.metadata_json,updated_at=excluded.updated_at,accessed_at=excluded.accessed_at,expires_at=excluded.expires_at,source=excluded.source,deleted_at=excluded.deleted_at,deleted_by=excluded.deleted_by,deletion_reason=excluded.deletion_reason,embedding_model=excluded.embedding_model,embedding_version=excluded.embedding_version,embedding_dimension=excluded.embedding_dimension,embedding_normalized=excluded.embedding_normalized")
        .bind(&e.id).bind(e.thread_id.as_str()).bind(e.scope.as_str()).bind(&e.key).bind(&e.value)
        .bind(e.metadata.to_string()).bind(e.created_at).bind(e.updated_at).bind(e.accessed_at)
        .bind(e.expires_at.unwrap_or(0)).bind(&e.source).bind(&e.workspace_id).bind(&e.owner_user_id).bind(&e.owner_agent_id)
        .bind(e.deleted_at).bind(&e.deleted_by).bind(&e.deletion_reason).bind(&e.embedding_model)
        .bind(&e.embedding_version).bind(e.embedding_dimension.map(i64::from)).bind(i64::from(e.embedding_normalized))
        .execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dream_status_transitions_are_atomic_and_superseded_workers_are_fenced() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("dream.sqlite"))
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("dream-status").unwrap();
        let access =
            MemoryAccessContext::for_session("workspace", &session, Some("owner".into()), None);
        store.ensure_memos_identity(&access).await.unwrap();
        store
            .create_memos_cube(&access, "cube", "Cube", None)
            .await
            .unwrap();
        let now = chrono::Utc::now().timestamp();
        sqlx::query("CREATE TRIGGER fail_dream_status BEFORE INSERT ON memos_task_status BEGIN SELECT RAISE(ABORT,'status failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .claim_dream_run(&access, "owner", "cube", "old")
                .await
                .is_err()
        );
        assert!(
            store
                .current_dream_run(&access, "owner", "cube")
                .await
                .unwrap()
                .is_none()
        );
        sqlx::query("DROP TRIGGER fail_dream_status")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .claim_dream_run(&access, "owner", "cube", "old")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            store
                .task_status(&access, "owner", "old", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "waiting"
        );
        assert!(
            store
                .start_dream_run(&access, "owner", "cube", "old")
                .await
                .unwrap()
        );
        store
            .claim_dream_run_replacing(&access, "owner", "cube", "new", Some("old"))
            .await
            .unwrap()
            .unwrap();
        assert!(
            !store
                .start_dream_run(&access, "owner", "cube", "old")
                .await
                .unwrap()
        );
        assert!(
            !store
                .fail_dream_run(&access, "owner", "cube", "old", "late error")
                .await
                .unwrap()
        );
        let old = store
            .task_status(&access, "owner", "old", now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(old["status"], "cancelled");
        assert_eq!(old["superseded_by"], "new");
        sqlx::query("CREATE TRIGGER fail_dream_status BEFORE INSERT ON memos_task_status BEGIN SELECT RAISE(ABORT,'status failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .commit_dream_outputs(&access, "cube", Vec::new(), &[], "new", 0)
                .await
                .is_err()
        );
        assert_eq!(
            store
                .current_dream_run(&access, "owner", "cube")
                .await
                .unwrap()
                .as_deref(),
            Some("new")
        );
        let receipts: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_dream_receipts")
            .fetch_one(&store.pool)
            .await
            .unwrap();
        assert_eq!(receipts, 0);
        sqlx::query("DROP TRIGGER fail_dream_status")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .commit_dream_outputs(&access, "cube", Vec::new(), &[], "new", 0)
            .await
            .unwrap();
        assert!(
            !store
                .fail_dream_run(&access, "owner", "cube", "new", "after commit")
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .task_status(&access, "owner", "new", now)
                .await
                .unwrap()
                .unwrap()["status"],
            "completed"
        );
        store
            .claim_dream_run(&access, "owner", "cube", "failure")
            .await
            .unwrap()
            .unwrap();
        assert!(
            store
                .fail_dream_run(&access, "owner", "cube", "failure", "model failed")
                .await
                .unwrap()
        );
        assert!(
            store
                .current_dream_run(&access, "owner", "cube")
                .await
                .unwrap()
                .is_none()
        );
        let failed = store
            .task_status(&access, "owner", "failure", now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["error"], "model failed");
    }

    #[tokio::test]
    async fn dream_signal_failure_rolls_back_memory_and_upsert_signals_resolved_id() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteMemoryStore::new(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        let session = poem_protocol::SessionId::new("dream-atomic").unwrap();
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
        let make = |value: &str| {
            let mut entry = MemoryEntry::new(
                session.clone(),
                crate::MemoryScope::Project,
                "key".into(),
                value.into(),
            )
            .with_ownership("workspace", Some("owner".into()), None);
            entry.metadata["mem_cube_id"] = "cube".into();
            entry
        };
        let first = make("original");
        sqlx::query("CREATE TRIGGER fail_dream_signal BEFORE INSERT ON memos_dream_signals BEGIN SELECT RAISE(ABORT,'injected signal failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .save_memories_in_cube_with_dream_signals(
                    &access,
                    "cube",
                    vec![first.clone()],
                    &[first.id.clone()]
                )
                .await
                .is_err()
        );
        assert!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[first.id.clone()])
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .dream_signal_snapshot(&access, "owner", "cube")
                .await
                .unwrap()
                .is_empty()
        );
        sqlx::query("DROP TRIGGER fail_dream_signal")
            .execute(&store.pool)
            .await
            .unwrap();
        let saved = store
            .save_memories_in_cube_with_dream_signals(
                &access,
                "cube",
                vec![first.clone()],
                &[first.id.clone()],
            )
            .await
            .unwrap();
        let second = make("updated");
        assert_ne!(second.id, saved[0].id);
        let updated = store
            .save_memories_in_cube_with_dream_signals(
                &access,
                "cube",
                vec![second.clone()],
                &[second.id.clone()],
            )
            .await
            .unwrap();
        assert_eq!(updated[0].id, saved[0].id);
        let signals = store
            .dream_signal_snapshot(&access, "owner", "cube")
            .await
            .unwrap();
        assert_eq!(signals.len(), 1);
        assert_eq!(signals[0].1, saved[0].id);
        assert!(
            store
                .save_memories_in_cube_with_dream_signals(
                    &access,
                    "cube",
                    vec![make("bad")],
                    &["outside-batch".into()]
                )
                .await
                .is_err()
        );
        assert_eq!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[saved[0].id.clone()])
                .await
                .unwrap()[0]
                .value,
            "updated"
        );
        let snapshot = store
            .claim_dream_run(&access, "owner", "cube", "first-run")
            .await
            .unwrap()
            .unwrap();
        let peer = SqliteMemoryStore::new(dir.path().join("memory.sqlite"))
            .await
            .unwrap();
        assert!(
            peer.claim_dream_run(&access, "owner", "cube", "competitor")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            !peer
                .finish_dream_run(&access, "owner", "cube", "competitor", Some(i64::MAX))
                .await
                .unwrap()
        );
        assert_eq!(
            peer.dream_signal_snapshot(&access, "owner", "cube")
                .await
                .unwrap(),
            snapshot
        );
        assert!(
            store
                .finish_dream_run(&access, "owner", "cube", "first-run", None)
                .await
                .unwrap()
        );
        let next = peer
            .claim_dream_run(&access, "owner", "cube", "next-run")
            .await
            .unwrap()
            .unwrap();
        assert!(
            !store
                .finish_dream_run(&access, "owner", "cube", "first-run", Some(i64::MAX))
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_dream_run(&access, "owner", "cube", "late-competitor")
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            peer.finish_dream_run(
                &access,
                "owner",
                "cube",
                "next-run",
                Some(next.last().unwrap().0)
            )
            .await
            .unwrap()
        );
        assert!(
            store
                .dream_signal_snapshot(&access, "owner", "cube")
                .await
                .unwrap()
                .is_empty()
        );
        store
            .record_dream_signal(&access, "owner", "cube", &saved[0].id)
            .await
            .unwrap();
        let snapshot = store
            .claim_dream_run(&access, "owner", "cube", "commit-run")
            .await
            .unwrap()
            .unwrap();
        let through = snapshot.last().unwrap().0;
        let source = store
            .get_memories_by_ids_in_cube(&access, "cube", &[saved[0].id.clone()])
            .await
            .unwrap()
            .pop()
            .unwrap();
        let mut output = make("dream insight");
        output.key = "dream-output".into();
        sqlx::query("CREATE TRIGGER fail_dream_receipt BEFORE INSERT ON memos_dream_receipts BEGIN SELECT RAISE(ABORT,'injected receipt failure'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .commit_dream_outputs(
                    &access,
                    "cube",
                    vec![output.clone()],
                    std::slice::from_ref(&source),
                    "commit-run",
                    through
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
        assert_eq!(
            store
                .dream_signal_snapshot(&access, "owner", "cube")
                .await
                .unwrap(),
            snapshot
        );
        assert!(
            peer.claim_dream_run(&access, "owner", "cube", "receipt-competitor")
                .await
                .unwrap()
                .is_none()
        );
        sqlx::query("DROP TRIGGER fail_dream_receipt")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .record_dream_signal(&access, "owner", "cube", &saved[0].id)
            .await
            .unwrap();
        store
            .commit_dream_outputs(
                &access,
                "cube",
                vec![output.clone()],
                &[source],
                "commit-run",
                through,
            )
            .await
            .unwrap();
        assert_eq!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[output.id.clone()])
                .await
                .unwrap()
                .len(),
            1
        );
        let later = peer
            .claim_dream_run(&access, "owner", "cube", "after-commit")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(later.len(), 1);
        assert!(later[0].0 > through);
        let mut replay = make("must not be written");
        replay.key = "replayed-output".into();
        assert!(
            peer.commit_dream_outputs(
                &access,
                "cube",
                vec![replay.clone()],
                &[],
                "commit-run",
                through
            )
            .await
            .unwrap()
            .is_empty()
        );
        assert!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[replay.id])
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .claim_dream_run(&access, "owner", "cube", "late-claim")
                .await
                .unwrap()
                .is_none()
        );
        peer.commit_dream_outputs(&access, "cube", Vec::new(), &[], "after-commit", later[0].0)
            .await
            .unwrap();
        assert!(
            store
                .dream_signal_snapshot(&access, "owner", "cube")
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .claim_dream_run(&access, "owner", "cube", "after-empty-commit")
                .await
                .unwrap()
                .is_some()
        );
        assert_eq!(
            peer.current_dream_run(&access, "owner", "cube")
                .await
                .unwrap()
                .as_deref(),
            Some("after-empty-commit")
        );
        store
            .record_dream_signal(&access, "owner", "cube", &saved[0].id)
            .await
            .unwrap();
        assert!(
            peer.claim_dream_run_replacing(
                &access,
                "owner",
                "cube",
                "recovery",
                Some("wrong-owner")
            )
            .await
            .unwrap()
            .is_none()
        );
        let recovered = peer
            .claim_dream_run_replacing(
                &access,
                "owner",
                "cube",
                "recovery",
                Some("after-empty-commit"),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(recovered.len(), 1);
        assert!(
            store
                .commit_dream_outputs(
                    &access,
                    "cube",
                    Vec::new(),
                    &[],
                    "after-empty-commit",
                    i64::MAX
                )
                .await
                .is_err()
        );
        assert!(
            !store
                .finish_dream_run(
                    &access,
                    "owner",
                    "cube",
                    "after-empty-commit",
                    Some(i64::MAX)
                )
                .await
                .unwrap()
        );
        assert!(
            store
                .claim_dream_run_replacing(
                    &access,
                    "owner",
                    "cube",
                    "late-recovery",
                    Some("after-empty-commit")
                )
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(
            peer.dream_signal_snapshot(&access, "owner", "cube")
                .await
                .unwrap(),
            recovered
        );
        peer.commit_dream_outputs(&access, "cube", Vec::new(), &[], "recovery", recovered[0].0)
            .await
            .unwrap();
        assert!(
            store
                .current_dream_run(&access, "owner", "cube")
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn derived_batches_reject_stale_sources_and_revoked_cube_atomically() {
        for change in [
            "unchanged",
            "updated",
            "deleted",
            "cube_deleted",
            "partial_write",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let store = SqliteMemoryStore::new(dir.path().join("memory.sqlite"))
                .await
                .unwrap();
            let session = poem_protocol::SessionId::new("guarded").unwrap();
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
            let make = |key: &str, value: &str| {
                let mut entry = MemoryEntry::new(
                    session.clone(),
                    crate::MemoryScope::Project,
                    key.into(),
                    value.into(),
                )
                .with_ownership("workspace", Some("owner".into()), None);
                entry.metadata["mem_cube_id"] = "cube".into();
                entry
            };
            let source = store
                .save_memories_in_cube(&access, "cube", vec![make("source", "original")])
                .await
                .unwrap()
                .pop()
                .unwrap();
            let source = store
                .get_memories_by_ids_in_cube(&access, "cube", &[source.id])
                .await
                .unwrap()
                .pop()
                .unwrap();
            match change {
                "updated" => {
                    let mut changed = source.clone();
                    changed.value = "new content".into();
                    store
                        .update_memory_in_cube(&access, "cube", changed)
                        .await
                        .unwrap();
                }
                "deleted" => {
                    store
                        .tombstone_memory_in_cube(&access, "cube", &session, "source", "deleted")
                        .await
                        .unwrap();
                }
                "cube_deleted" => {
                    store.delete_memos_cube(&access, "cube").await.unwrap();
                }
                _ => {}
            }
            let mut writes = vec![make("derived", "model output")];
            if change == "partial_write" {
                // The second ID collides with an existing record's logical key;
                // failure after the first insert must roll back that insert.
                let mut invalid = make("other", "invalid");
                invalid.id = source.id.clone();
                writes.push(invalid);
            }
            let result = store
                .save_memories_in_cube_from_sources(&access, "cube", writes, &[source])
                .await;
            assert_eq!(result.is_ok(), change == "unchanged", "{change}");
            let derived =
                sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM memories WHERE key='derived'")
                    .fetch_one(&store.pool)
                    .await
                    .unwrap();
            assert_eq!(derived, i64::from(change == "unchanged"), "{change}");
        }
    }
}
