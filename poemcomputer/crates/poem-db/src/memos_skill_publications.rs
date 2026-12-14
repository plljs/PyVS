//! Trusted publication intents and atomic canonical-memory receipts.
use crate::{
    DatabaseError, DatabaseResult, MemoryAccessContext, MemoryEntry,
    sqlite_async::SqliteMemoryStore,
};

// Both discovery queries alias the journal as p. Preserve historical and copied
// references, and preserve a LOCAL file owned by a record without a serving URL.
const GC_CANDIDATE_SQL: &str = "(p.state!='committed' OR NOT EXISTS(SELECT 1 FROM memories m WHERE (p.backend='LOCAL' AND m.id=p.memory_id AND COALESCE(json_extract(m.metadata_json,'$.url'),'')='') OR instr(m.metadata_json,substr(json_extract(p.locator,'$.filename'),-36))>0 OR instr(m.value,substr(json_extract(p.locator,'$.filename'),-36))>0))";

pub(crate) async fn initialize(pool: &sqlx::SqlitePool) -> DatabaseResult<()> {
    // Guard all SQL memory writers, including imports and the generic store.
    // Match the immutable UUID + .zip suffix (last 36 chars), which survives
    // URL encoding of a Unicode skill name. Short legacy/test names use their
    // entire filename. This also protects references under another memory ID.
    for event in ["INSERT", "UPDATE"] {
        let statement = format!(
            "CREATE TRIGGER IF NOT EXISTS memos_skill_fence_v2_{event} BEFORE {event} ON memories WHEN EXISTS(SELECT 1 FROM memos_skill_publications p WHERE p.state IN ('cleaning','cleaned') AND ((p.backend='LOCAL' AND p.memory_id=NEW.id AND p.workspace=NEW.workspace_id AND p.user_id IS NEW.owner_user_id AND p.cube_id=json_extract(NEW.metadata_json,'$.mem_cube_id') AND json_extract(NEW.metadata_json,'$.memory_type')='SkillMemory') OR (((p.backend='LOCAL' AND json_extract(p.locator,'$.publish_protocol')='sqlite-fenced-v1') OR (p.backend='OSS' AND json_extract(p.locator,'$.publish_protocol')='oss-intent-v1')) AND length(json_extract(p.locator,'$.filename'))>0 AND (instr(NEW.metadata_json,substr(json_extract(p.locator,'$.filename'),-36))>0 OR instr(NEW.value,substr(json_extract(p.locator,'$.filename'),-36))>0)))) BEGIN SELECT RAISE(ABORT,'Skill publication was fenced for cleanup'); END"
        );
        sqlx::query(&statement)
            .execute(pool)
            .await
            .map_err(DatabaseError::Sqlite)?;
    }
    Ok(())
}

impl SqliteMemoryStore {
    /// Upgrade a legacy journal only after trusted repository code validates its
    /// complete locator against the current configured namespace. Compare the
    /// exact old descriptor under the writer lock; retain state, age and receipt.
    pub async fn upgrade_legacy_skill_publication(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        publication: &str,
        backend: &str,
        previous: &serde_json::Value,
    ) -> DatabaseResult<bool> {
        let protocol = match backend {
            "LOCAL" => "sqlite-fenced-v1",
            "OSS" => "oss-intent-v1",
            _ => {
                return Err(DatabaseError::InvalidInput(
                    "unsupported Skill backend".into(),
                ));
            }
        };
        if !previous.is_object() || !previous["publish_protocol"].is_null() {
            return Err(DatabaseError::InvalidInput(
                "not a legacy Skill descriptor".into(),
            ));
        }
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill migration requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let current: Option<String> = sqlx::query_scalar("SELECT locator FROM memos_skill_publications WHERE publication_id=? AND workspace=? AND user_id=? AND cube_id=? AND backend=? AND state IN ('pending','published','committed','cleaning','cleaned') AND json_extract(locator,'$.publish_protocol') IS NULL")
            .bind(publication).bind(&access.workspace_id).bind(user).bind(cube).bind(backend)
            .fetch_optional(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        let Some(current) = current else {
            return Ok(false);
        };
        let current: serde_json::Value = serde_json::from_str(&current)
            .map_err(|error| DatabaseError::InvalidInput(error.to_string()))?;
        if &current != previous {
            return Ok(false);
        }
        let mut upgraded = previous.clone();
        upgraded["publish_protocol"] = protocol.into();
        upgraded["migrated_legacy_journal"] = true.into();
        sqlx::query("UPDATE memos_skill_publications SET locator=? WHERE publication_id=? AND workspace=? AND user_id=? AND cube_id=?")
            .bind(upgraded.to_string()).bind(publication).bind(&access.workspace_id).bind(user).bind(cube)
            .execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(true)
    }

    /// Discover recoverable intents and committed objects whose references
    /// may have been released. Ownership is checked again during reclamation.
    pub async fn stale_skill_publication_scopes(
        &self,
        access: &MemoryAccessContext,
        cubes: Option<&[String]>,
        cutoff: i64,
    ) -> DatabaseResult<Vec<(String, String, String)>> {
        if !access.system {
            return Err(DatabaseError::InvalidInput(
                "Skill recovery discovery requires system context".into(),
            ));
        }
        let cubes = cubes
            .map(serde_json::to_string)
            .transpose()
            .map_err(|e| DatabaseError::InvalidInput(e.to_string()))?;
        let query = format!(
            "SELECT p.workspace,p.user_id,p.cube_id FROM memos_skill_publications p JOIN memos_cubes c ON c.workspace=p.workspace AND c.cube_id=p.cube_id AND c.is_active=1 JOIN memos_users u ON u.workspace=p.workspace AND u.user_id=p.user_id AND u.is_active=1 WHERE ((p.backend='LOCAL' AND json_extract(p.locator,'$.publish_protocol')='sqlite-fenced-v1') OR (p.backend='OSS' AND json_extract(p.locator,'$.publish_protocol')='oss-intent-v1') OR json_extract(p.locator,'$.publish_protocol') IS NULL) AND (p.state='cleaning' OR ((p.state IN ('pending','published','committed') OR (p.backend='OSS' AND p.state='cleaned')) AND p.updated_at<=?)) AND {GC_CANDIDATE_SQL} AND (? OR p.workspace=?) AND (? IS NULL OR p.user_id=?) AND (? IS NULL OR p.cube_id IN (SELECT value FROM json_each(?))) AND (u.role IN ('ROOT','ADMIN') OR c.owner_id=u.user_id OR EXISTS(SELECT 1 FROM memos_user_cubes a WHERE a.workspace=p.workspace AND a.cube_id=p.cube_id AND a.user_id=p.user_id)) GROUP BY p.workspace,p.user_id,p.cube_id ORDER BY MIN(p.updated_at),p.workspace,p.user_id,p.cube_id LIMIT 100"
        );
        sqlx::query_as(&query)
            .bind(cutoff)
            .bind(access.allow_cross_workspace)
            .bind(&access.workspace_id)
            .bind(&access.user_id)
            .bind(&access.user_id)
            .bind(&cubes)
            .bind(&cubes)
            .fetch_all(&self.pool)
            .await
            .map_err(DatabaseError::Sqlite)
    }

    pub async fn stale_skill_publications(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        cutoff: i64,
    ) -> DatabaseResult<Vec<(String, serde_json::Value)>> {
        self.stale_skill_publications_for_backend(access, cube, cutoff, "LOCAL")
            .await
    }
    pub async fn stale_skill_publications_for_backend(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        cutoff: i64,
        backend: &str,
    ) -> DatabaseResult<Vec<(String, serde_json::Value)>> {
        if !matches!(backend, "LOCAL" | "OSS") {
            return Err(DatabaseError::InvalidInput(
                "unsupported Skill publication backend".into(),
            ));
        }
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill recovery requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let query = format!(
            "SELECT publication_id,locator FROM memos_skill_publications p WHERE workspace=? AND user_id=? AND cube_id=? AND backend=? AND (json_extract(locator,'$.publish_protocol')=CASE backend WHEN 'LOCAL' THEN 'sqlite-fenced-v1' ELSE 'oss-intent-v1' END OR json_extract(locator,'$.publish_protocol') IS NULL) AND (state='cleaning' OR ((state IN ('pending','published','committed') OR (backend='OSS' AND state='cleaned')) AND updated_at<=?)) AND {GC_CANDIDATE_SQL} ORDER BY updated_at,publication_id LIMIT 100"
        );
        let rows: Vec<(String, String)> = sqlx::query_as(&query)
            .bind(&access.workspace_id)
            .bind(user)
            .bind(cube)
            .bind(backend)
            .bind(cutoff)
            .fetch_all(&mut *tx)
            .await
            .map_err(DatabaseError::Sqlite)?;
        rows.into_iter()
            .map(|(id, locator)| {
                serde_json::from_str(&locator)
                    .map(|value| (id, value))
                    .map_err(|e| DatabaseError::InvalidInput(e.to_string()))
            })
            .collect()
    }

    /// Move skipped/failing candidates behind older work without changing
    /// ownership. A batch of protected references cannot starve later orphans.
    pub async fn defer_skill_publication_recovery(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        publication: &str,
    ) -> DatabaseResult<()> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill recovery requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        sqlx::query("UPDATE memos_skill_publications SET updated_at=MAX(updated_at+1,?) WHERE publication_id=? AND workspace=? AND user_id=? AND cube_id=? AND (state IN ('pending','published','cleaning','committed') OR (backend='OSS' AND state='cleaned'))")
            .bind(chrono::Utc::now().timestamp()).bind(publication).bind(&access.workspace_id).bind(user).bind(cube).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }

    /// Recheck staleness and references under the publisher/commit writer lock.
    pub async fn claim_stale_skill_publication_cleanup(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        publication: &str,
        cutoff: i64,
    ) -> DatabaseResult<bool> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill recovery requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        // Detach a retired object's former memory ID in this transaction. Its
        // replacement remains editable, while the immutable filename tombstone
        // still rejects every attempt to resurrect a deleted reference.
        let affected = sqlx::query("UPDATE memos_skill_publications SET locator=CASE WHEN state='committed' THEN json_set(locator,'$.retired_memory_id',memory_id) ELSE locator END,memory_id=CASE WHEN state='committed' THEN 'retired:'||publication_id ELSE memory_id END,state='cleaning',updated_at=? WHERE publication_id=? AND workspace=? AND user_id=? AND cube_id=? AND ((backend='LOCAL' AND json_extract(locator,'$.publish_protocol')='sqlite-fenced-v1') OR (backend='OSS' AND json_extract(locator,'$.publish_protocol')='oss-intent-v1')) AND length(json_extract(locator,'$.filename'))>0 AND (state='cleaning' OR ((state IN ('pending','published','committed') OR (backend='OSS' AND state='cleaned')) AND updated_at<=?)) AND NOT EXISTS(SELECT 1 FROM memories m WHERE (memos_skill_publications.backend='LOCAL' AND m.id=memos_skill_publications.memory_id AND (memos_skill_publications.state!='committed' OR COALESCE(json_extract(m.metadata_json,'$.url'),'')='')) OR instr(m.metadata_json,substr(json_extract(memos_skill_publications.locator,'$.filename'),-36))>0 OR instr(m.value,substr(json_extract(memos_skill_publications.locator,'$.filename'),-36))>0)")
            .bind(chrono::Utc::now().timestamp()).bind(publication).bind(&access.workspace_id).bind(user).bind(cube).bind(cutoff).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected();
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(affected == 1)
    }
    /// The filesystem publication runs under the same SQLite writer lock as
    /// recovery fencing. A delayed publisher can never write after cleanup.
    pub async fn publish_skill_publication(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        publication: &str,
        publish: impl FnOnce() -> DatabaseResult<()>,
    ) -> DatabaseResult<()> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill publication requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_skill_publications WHERE publication_id=? AND workspace=? AND user_id=? AND cube_id=? AND state='pending'")
            .bind(publication).bind(&access.workspace_id).bind(user).bind(cube).fetch_one(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        if pending != 1 {
            return Err(DatabaseError::InvalidInput(
                "Skill publication no longer owns its intent".into(),
            ));
        }
        publish()?;
        sqlx::query("UPDATE memos_skill_publications SET state='published',updated_at=? WHERE publication_id=?")
            .bind(chrono::Utc::now().timestamp()).bind(publication).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }
    pub async fn register_skill_publication(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        memory: &str,
        publication: &str,
        locator: &serde_json::Value,
    ) -> DatabaseResult<()> {
        self.register_skill_publication_for_backend(
            access,
            cube,
            memory,
            publication,
            "LOCAL",
            locator,
        )
        .await
    }
    pub async fn register_skill_publication_for_backend(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        memory: &str,
        publication: &str,
        backend: &str,
        locator: &serde_json::Value,
    ) -> DatabaseResult<()> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill publication requires user".into()))?;
        if memory.trim().is_empty()
            || publication.trim().is_empty()
            || !locator.is_object()
            || !matches!(backend, "LOCAL" | "OSS")
        {
            return Err(DatabaseError::InvalidInput(
                "invalid Skill publication intent".into(),
            ));
        }
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let now = chrono::Utc::now().timestamp();
        sqlx::query("INSERT INTO memos_skill_publications(publication_id,workspace,user_id,cube_id,memory_id,backend,locator,state,created_at,updated_at) VALUES(?,?,?,?,?,?,?,'pending',?,?)")
            .bind(publication).bind(&access.workspace_id).bind(user).bind(cube).bind(memory).bind(backend).bind(locator.to_string()).bind(now).bind(now).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?;
        tx.commit().await.map_err(DatabaseError::Sqlite)
    }

    /// OSS PUT is outside the SQLite transaction. A delayed acknowledgement
    /// cannot resurrect a reclaimed object or deliver its URL to a caller.
    pub async fn acknowledge_skill_publication(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        publication: &str,
        memory: &str,
    ) -> DatabaseResult<bool> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill publication requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let affected = sqlx::query("UPDATE memos_skill_publications SET state='published',memory_id=?,updated_at=? WHERE publication_id=? AND workspace=? AND user_id=? AND cube_id=? AND backend='OSS' AND state='pending' AND json_extract(locator,'$.intended_memory_id')=?")
            .bind(memory).bind(chrono::Utc::now().timestamp()).bind(publication).bind(&access.workspace_id).bind(user).bind(cube).bind(memory).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected();
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(affected == 1)
    }

    /// Fence future memory commits before deleting a trusted publication.
    /// Reclaiming workers may repeat deletion of the same immutable object;
    /// committed and caller-retained objects can never acquire this fence.
    pub async fn claim_skill_publication_cleanup(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        publication: &str,
    ) -> DatabaseResult<bool> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill publication requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let affected = sqlx::query("UPDATE memos_skill_publications SET state='cleaning',updated_at=? WHERE publication_id=? AND workspace=? AND user_id=? AND cube_id=? AND state IN ('pending','published','cleaning') AND NOT EXISTS(SELECT 1 FROM memories m WHERE (memos_skill_publications.backend='LOCAL' AND m.id=memos_skill_publications.memory_id) OR instr(m.metadata_json,substr(json_extract(memos_skill_publications.locator,'$.filename'),-36))>0 OR instr(m.value,substr(json_extract(memos_skill_publications.locator,'$.filename'),-36))>0)")
            .bind(chrono::Utc::now().timestamp()).bind(publication).bind(&access.workspace_id).bind(user).bind(cube).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected();
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(affected == 1)
    }

    /// Direct SDK handoff retains the object independently of canonical writes.
    /// A successful deletion may acknowledge only a previously fenced intent.
    pub async fn finish_skill_publication(
        &self,
        access: &MemoryAccessContext,
        cube: &str,
        publication: &str,
        retained: bool,
    ) -> DatabaseResult<bool> {
        let user = access
            .user_id
            .as_deref()
            .ok_or_else(|| DatabaseError::InvalidInput("Skill publication requires user".into()))?;
        let mut tx = crate::sqlite_async::begin_write_transaction(&self.pool).await?;
        Self::authorize_scheduler_cube(&mut tx, access, user, cube).await?;
        let affected = sqlx::query("UPDATE memos_skill_publications SET state=?,updated_at=? WHERE publication_id=? AND workspace=? AND user_id=? AND cube_id=? AND (state=? OR (? AND state='published'))")
            .bind(if retained { "retained" } else { "cleaned" }).bind(chrono::Utc::now().timestamp()).bind(publication).bind(&access.workspace_id).bind(user).bind(cube).bind(if retained { "pending" } else { "cleaning" }).bind(retained).execute(&mut *tx).await.map_err(DatabaseError::Sqlite)?.rows_affected();
        tx.commit().await.map_err(DatabaseError::Sqlite)?;
        Ok(affected == 1)
    }

    pub(crate) async fn receipt_skill_publications(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        access: &MemoryAccessContext,
        entry: &MemoryEntry,
        intent_memory: &str,
    ) -> DatabaseResult<()> {
        if entry.metadata["memory_type"] != "SkillMemory" {
            return Ok(());
        }
        let cube = entry.metadata["mem_cube_id"].as_str().unwrap_or("");
        let invalid: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM memos_skill_publications WHERE workspace=? AND user_id IS ? AND cube_id=? AND memory_id=? AND (backend='LOCAL' OR json_extract(locator,'$.url')=?) AND state NOT IN ('pending','published','retained','committed')")
            .bind(&access.workspace_id).bind(&access.user_id).bind(cube).bind(intent_memory).bind(entry.metadata["url"].as_str()).fetch_one(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        if invalid != 0 {
            return Err(DatabaseError::InvalidInput(
                "Skill publication was already compensated".into(),
            ));
        }
        sqlx::query("UPDATE memos_skill_publications SET state='committed',memory_id=?,updated_at=? WHERE workspace=? AND user_id IS ? AND cube_id=? AND memory_id=? AND (backend='LOCAL' OR json_extract(locator,'$.url')=?) AND state IN ('pending','published','retained')")
            .bind(&entry.id).bind(chrono::Utc::now().timestamp()).bind(&access.workspace_id).bind(&access.user_id).bind(cube).bind(intent_memory).bind(entry.metadata["url"].as_str()).execute(&mut **tx).await.map_err(DatabaseError::Sqlite)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn legacy_upgrade_compares_descriptor_preserves_age_and_state_and_rechecks_acl() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.sqlite");
        let (store, access, entry) = fixture(&path).await;
        let old = serde_json::json!({"filename":"archive.0123456789abcdef0123456789abcdef.zip"});
        store
            .register_skill_publication(&access, "cube", &entry.id, "legacy", &old)
            .await
            .unwrap();
        store
            .publish_skill_publication(&access, "cube", "legacy", || Ok(()))
            .await
            .unwrap();
        sqlx::query(
            "UPDATE memos_skill_publications SET updated_at=1 WHERE publication_id='legacy'",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        let wrong = serde_json::json!({"filename":"changed.zip"});
        assert!(
            !store
                .upgrade_legacy_skill_publication(&access, "cube", "legacy", "LOCAL", &wrong)
                .await
                .unwrap()
        );
        let mut foreign = access.clone();
        foreign.user_id = Some("foreign".into());
        assert!(
            store
                .upgrade_legacy_skill_publication(&foreign, "cube", "legacy", "LOCAL", &old)
                .await
                .is_err()
        );
        assert!(
            store
                .upgrade_legacy_skill_publication(&access, "cube", "legacy", "LOCAL", &old)
                .await
                .unwrap()
        );
        assert!(
            !store
                .upgrade_legacy_skill_publication(&access, "cube", "legacy", "LOCAL", &old)
                .await
                .unwrap()
        );
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        let row: (String,i64,String) = sqlx::query_as("SELECT state,updated_at,locator FROM memos_skill_publications WHERE publication_id='legacy'")
            .fetch_one(&store.pool).await.unwrap();
        assert_eq!(row.0, "published");
        assert_eq!(row.1, 1);
        let locator: serde_json::Value = serde_json::from_str(&row.2).unwrap();
        assert_eq!(locator["filename"], old["filename"]);
        assert_eq!(locator["publish_protocol"], "sqlite-fenced-v1");
        assert!(
            store
                .claim_stale_skill_publication_cleanup(&access, "cube", "legacy", 1)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn committed_gc_protects_copied_and_historical_references_and_keeps_replacement_editable()
    {
        use crate::MemoryStore;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gc.sqlite");
        let (store, access, mut original) = fixture(&path).await;
        let filename = format!("old.{}.zip", uuid::Uuid::new_v4().simple());
        let url = format!("https://host/download/{filename}");
        let locator =
            serde_json::json!({"filename":filename,"publish_protocol":"sqlite-fenced-v1"});
        original.metadata["url"] = url.clone().into();
        store
            .register_skill_publication(&access, "cube", &original.id, "old-publication", &locator)
            .await
            .unwrap();
        store
            .save_memories_in_cube(&access, "cube", vec![original.clone()])
            .await
            .unwrap();
        assert!(
            store
                .stale_skill_publications(&access, "cube", i64::MAX)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .claim_stale_skill_publication_cleanup(&access, "cube", "old-publication", i64::MAX)
                .await
                .unwrap()
        );
        let mut alias = original.clone();
        alias.id = uuid::Uuid::new_v4().to_string();
        alias.key = "alias".into();
        alias.metadata["history"] = serde_json::json!([{"url":url}]);
        store.save_memory(alias.clone()).await.unwrap();
        // Updating only metadata avoids introducing a body history reference.
        original.metadata["url"] = "https://host/download/new-version.zip".into();
        store
            .save_memories_in_cube(&access, "cube", vec![original.clone()])
            .await
            .unwrap();
        assert!(
            !store
                .claim_stale_skill_publication_cleanup(&access, "cube", "old-publication", i64::MAX)
                .await
                .unwrap()
        );
        alias.metadata["url"] = "".into();
        alias.metadata["history"] = serde_json::json!([{"url":url}]);
        store.save_memory(alias.clone()).await.unwrap();
        assert!(
            !store
                .claim_stale_skill_publication_cleanup(&access, "cube", "old-publication", i64::MAX)
                .await
                .unwrap()
        );
        alias.metadata["history"] = serde_json::json!([]);
        // Histories are immutable through normal saves. Model the record purge
        // performed by retention, which actually releases the final reference.
        sqlx::query("DELETE FROM memories WHERE id=?")
            .bind(&alias.id)
            .execute(&store.pool)
            .await
            .unwrap();
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(
            store
                .stale_skill_publications(&access, "cube", i64::MAX)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .stale_skill_publication_scopes(&MemoryAccessContext::system(), None, i64::MAX)
                .await
                .unwrap()
                .len(),
            1
        );
        let mut foreign = access.clone();
        foreign.user_id = Some("foreign".into());
        assert!(
            store
                .claim_stale_skill_publication_cleanup(
                    &foreign,
                    "cube",
                    "old-publication",
                    i64::MAX
                )
                .await
                .is_err()
        );
        assert!(
            store
                .claim_stale_skill_publication_cleanup(&access, "cube", "old-publication", i64::MAX)
                .await
                .unwrap()
        );
        let retired: (String,String) = sqlx::query_as("SELECT memory_id,json_extract(locator,'$.retired_memory_id') FROM memos_skill_publications WHERE publication_id='old-publication'").fetch_one(&store.pool).await.unwrap();
        assert_eq!(retired.0, "retired:old-publication");
        assert_eq!(retired.1, original.id);
        store
            .finish_skill_publication(&access, "cube", "old-publication", false)
            .await
            .unwrap();
        original.value = "replacement remains editable".into();
        store
            .save_memories_in_cube(&access, "cube", vec![original.clone()])
            .await
            .unwrap();
        alias.metadata["url"] = url.into();
        assert!(store.save_memory(alias).await.is_err());
        assert!(
            store
                .stale_skill_publications(&access, "cube", i64::MAX)
                .await
                .unwrap()
                .is_empty()
        );

        // A current LOCAL record without a serving URL still owns its ZIP.
        let mut private = original;
        private.id = uuid::Uuid::new_v4().to_string();
        private.key = "private".into();
        private.metadata["url"] = "".into();
        store.register_skill_publication(&access,"cube",&private.id,"private",&serde_json::json!({"filename":"private.zip","publish_protocol":"sqlite-fenced-v1"})).await.unwrap();
        store
            .save_memories_in_cube(&access, "cube", vec![private])
            .await
            .unwrap();
        assert!(
            !store
                .claim_stale_skill_publication_cleanup(&access, "cube", "private", i64::MAX)
                .await
                .unwrap()
        );
        assert!(
            store
                .stale_skill_publications(&access, "cube", i64::MAX)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn committed_gc_and_new_alias_creation_are_serialized() {
        use crate::MemoryStore;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gc-race.sqlite");
        let (store, access, template) = fixture(&path).await;
        let second = SqliteMemoryStore::new(&path).await.unwrap();
        for index in 0..12 {
            let filename = format!("race.{}.zip", uuid::Uuid::new_v4().simple());
            let publication = format!("committed-{index}");
            let mut original = template.clone();
            original.id = uuid::Uuid::new_v4().to_string();
            original.key = format!("original-{index}");
            original.metadata["url"] = format!("https://host/{filename}").into();
            store
                .register_skill_publication(
                    &access,
                    "cube",
                    &original.id,
                    &publication,
                    &serde_json::json!({"filename":filename,"publish_protocol":"sqlite-fenced-v1"}),
                )
                .await
                .unwrap();
            store
                .save_memories_in_cube(&access, "cube", vec![original.clone()])
                .await
                .unwrap();
            let mut alias = original.clone();
            alias.id = uuid::Uuid::new_v4().to_string();
            alias.key = format!("alias-{index}");
            original.metadata["url"] = "https://host/replacement.zip".into();
            store
                .save_memories_in_cube(&access, "cube", vec![original])
                .await
                .unwrap();
            let (claimed, saved) = tokio::join!(
                store.claim_stale_skill_publication_cleanup(
                    &access,
                    "cube",
                    &publication,
                    i64::MAX
                ),
                second.save_memory(alias)
            );
            let claimed = claimed.unwrap();
            assert_eq!(saved.is_ok(), !claimed);
            assert_eq!(
                state(&store, &publication).await,
                if claimed { "cleaning" } else { "committed" }
            );
        }
    }

    #[tokio::test]
    async fn oss_receipts_require_the_actual_url_and_cleaned_tombstones_are_reswept() {
        use crate::MemoryStore;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("oss.sqlite");
        let (store, access, mut entry) = fixture(&path).await;
        let filename = format!("茶.{}.zip", uuid::Uuid::new_v4().simple());
        let url = format!("https://bucket.example/skills/{filename}");
        let locator = serde_json::json!({"filename":filename,"url":url,"publish_protocol":"oss-intent-v1","intended_memory_id":entry.id});
        store
            .register_skill_publication_for_backend(
                &access,
                "cube",
                "oss-pending:failed",
                "failed",
                "OSS",
                &locator,
            )
            .await
            .unwrap();
        assert!(
            !store
                .acknowledge_skill_publication(&access, "cube", "failed", "wrong-memory")
                .await
                .unwrap()
        );
        assert!(
            store
                .acknowledge_skill_publication(&access, "cube", "failed", &entry.id)
                .await
                .unwrap()
        );
        // A timed-out acknowledgement can still finish in the background.
        // The fallback memory without that URL must not retain its object.
        store
            .save_memories_in_cube(&access, "cube", vec![entry.clone()])
            .await
            .unwrap();
        assert_eq!(state(&store, "failed").await, "published");
        assert!(
            store
                .stale_skill_publications(&access, "cube", i64::MAX)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .stale_skill_publications_for_backend(&access, "cube", i64::MAX, "OSS")
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .claim_stale_skill_publication_cleanup(&access, "cube", "failed", i64::MAX)
                .await
                .unwrap()
        );
        assert!(
            store
                .finish_skill_publication(&access, "cube", "failed", false)
                .await
                .unwrap()
        );
        assert!(
            !store
                .acknowledge_skill_publication(&access, "cube", "failed", &entry.id)
                .await
                .unwrap()
        );
        assert!(
            store
                .stale_skill_publications_for_backend(&access, "cube", 0, "OSS")
                .await
                .unwrap()
                .is_empty()
        );
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(
            store
                .stale_skill_publication_scopes(&MemoryAccessContext::system(), None, i64::MAX)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .claim_stale_skill_publication_cleanup(&access, "cube", "failed", i64::MAX)
                .await
                .unwrap()
        );
        assert!(
            store
                .finish_skill_publication(&access, "cube", "failed", false)
                .await
                .unwrap()
        );
        // The same fallback record remains editable; an actual dead-object
        // reference under any memory ID is rejected by the storage trigger.
        entry.value = "fallback updated".into();
        store.save_memory(entry.clone()).await.unwrap();
        entry.id = uuid::Uuid::new_v4().to_string();
        entry.key = "dead-ref".into();
        entry.metadata["url"] = url.clone().into();
        assert!(store.save_memory(entry.clone()).await.is_err());

        let filename = format!("skill.{}.zip", uuid::Uuid::new_v4().simple());
        let url = format!("https://bucket.example/skills/{filename}");
        entry.id = uuid::Uuid::new_v4().to_string();
        entry.key = "success".into();
        entry.metadata["url"] = url.clone().into();
        let locator = serde_json::json!({"filename":filename,"url":url,"publish_protocol":"oss-intent-v1","intended_memory_id":entry.id});
        store
            .register_skill_publication_for_backend(
                &access,
                "cube",
                "oss-pending:success",
                "success",
                "OSS",
                &locator,
            )
            .await
            .unwrap();
        assert!(
            store
                .acknowledge_skill_publication(&access, "cube", "success", &entry.id)
                .await
                .unwrap()
        );
        sqlx::query("CREATE TRIGGER fail_oss_receipt BEFORE UPDATE ON memos_skill_publications WHEN NEW.state='committed' BEGIN SELECT RAISE(ABORT,'receipt failed'); END").execute(&store.pool).await.unwrap();
        assert!(
            store
                .save_memories_in_cube(&access, "cube", vec![entry.clone()])
                .await
                .is_err()
        );
        assert!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[entry.id.clone()])
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(state(&store, "success").await, "published");
        sqlx::query("DROP TRIGGER fail_oss_receipt")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .save_memories_in_cube(&access, "cube", vec![entry])
            .await
            .unwrap();
        assert_eq!(state(&store, "success").await, "committed");
        assert!(
            !store
                .claim_stale_skill_publication_cleanup(&access, "cube", "success", i64::MAX)
                .await
                .unwrap()
        );
        store
            .create_memos_user(
                &access,
                "member",
                "Member",
                crate::memos_users::UserRole::User,
            )
            .await
            .unwrap();
        store
            .grant_memos_cube(&access, "cube", "member")
            .await
            .unwrap();
        let mut member = access.clone();
        member.user_id = Some("member".into());
        store
            .register_skill_publication_for_backend(
                &member,
                "cube",
                "member-pending",
                "member-publication",
                "OSS",
                &locator,
            )
            .await
            .unwrap();
        let scopes = store
            .stale_skill_publication_scopes(&MemoryAccessContext::system(), None, i64::MAX)
            .await
            .unwrap();
        assert!(scopes.iter().any(|(_, user, _)| user == "member"));
        store
            .revoke_memos_cube(&access, "cube", "member")
            .await
            .unwrap();
        let scopes = store
            .stale_skill_publication_scopes(&MemoryAccessContext::system(), None, i64::MAX)
            .await
            .unwrap();
        assert!(!scopes.iter().any(|(_, user, _)| user == "member"));
    }

    #[tokio::test]
    async fn stale_recovery_is_scoped_protects_references_and_fences_all_memory_writers() {
        use crate::MemoryStore;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recovery.sqlite");
        let (store, access, entry) = fixture(&path).await;
        let locator =
            serde_json::json!({"filename":"unique.zip","publish_protocol":"sqlite-fenced-v1"});
        store
            .register_skill_publication(&access, "cube", &entry.id, "stale", &locator)
            .await
            .unwrap();
        store
            .register_skill_publication(
                &access,
                "cube",
                "legacy-memory",
                "legacy",
                &serde_json::json!({"filename":"legacy.zip"}),
            )
            .await
            .unwrap();
        assert!(
            store
                .stale_skill_publications(&access, "cube", 0)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !store
                .claim_stale_skill_publication_cleanup(&access, "cube", "stale", 0)
                .await
                .unwrap()
        );
        sqlx::query("UPDATE memos_skill_publications SET updated_at=0")
            .execute(&store.pool)
            .await
            .unwrap();
        assert_eq!(
            store
                .stale_skill_publications(&access, "cube", 0)
                .await
                .unwrap()
                .len(),
            2
        );
        assert!(
            store
                .stale_skill_publication_scopes(&access, None, 0)
                .await
                .is_err()
        );
        let mut system = MemoryAccessContext::system();
        assert_eq!(
            store
                .stale_skill_publication_scopes(&system, None, 0)
                .await
                .unwrap()
                .len(),
            1
        );
        assert!(
            store
                .stale_skill_publication_scopes(&system, Some(&[]), 0)
                .await
                .unwrap()
                .is_empty()
        );
        system.allow_cross_workspace = false;
        system.workspace_id = "different".into();
        assert!(
            store
                .stale_skill_publication_scopes(&system, None, 0)
                .await
                .unwrap()
                .is_empty()
        );
        system.workspace_id = "workspace".into();
        system.user_id = Some("different".into());
        assert!(
            store
                .stale_skill_publication_scopes(&system, None, 0)
                .await
                .unwrap()
                .is_empty()
        );
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert!(
            store
                .claim_stale_skill_publication_cleanup(&access, "cube", "stale", 0)
                .await
                .unwrap()
        );
        let invoked = std::sync::atomic::AtomicBool::new(false);
        assert!(
            store
                .publish_skill_publication(&access, "cube", "stale", || {
                    invoked.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })
                .await
                .is_err()
        );
        assert!(!invoked.load(std::sync::atomic::Ordering::SeqCst));
        assert!(store.save_memory(entry.clone()).await.is_err());
        let mut copied = entry.clone();
        copied.id = uuid::Uuid::new_v4().to_string();
        copied.key = "copied".into();
        copied.metadata["url"] = "https://host/download/unique.zip".into();
        assert!(store.save_memory(copied.clone()).await.is_err());
        store
            .finish_skill_publication(&access, "cube", "stale", false)
            .await
            .unwrap();
        assert!(store.save_memory(copied).await.is_err());

        let mut referenced = entry;
        referenced.id = uuid::Uuid::new_v4().to_string();
        referenced.key = "referenced".into();
        let suffix = format!("{}.zip", uuid::Uuid::new_v4().simple());
        let another = serde_json::json!({"filename":format!("茶.{suffix}"),"publish_protocol":"sqlite-fenced-v1"});
        store
            .register_skill_publication(&access, "cube", "uncommitted", "referenced", &another)
            .await
            .unwrap();
        store
            .publish_skill_publication(&access, "cube", "referenced", || Ok(()))
            .await
            .unwrap();
        assert_eq!(state(&store, "referenced").await, "published");
        referenced.metadata["url"] = format!("https://host/download/%E8%8C%B6.{suffix}").into();
        store.save_memory(referenced).await.unwrap();
        assert!(
            !store
                .claim_stale_skill_publication_cleanup(&access, "cube", "referenced", i64::MAX)
                .await
                .unwrap()
        );
        assert!(
            !store
                .claim_skill_publication_cleanup(&access, "cube", "referenced")
                .await
                .unwrap()
        );
        sqlx::query(
            "UPDATE memos_skill_publications SET updated_at=0 WHERE publication_id='referenced'",
        )
        .execute(&store.pool)
        .await
        .unwrap();
        assert_eq!(
            store
                .stale_skill_publications(&access, "cube", 0)
                .await
                .unwrap()
                .len(),
            2
        );
        store
            .defer_skill_publication_recovery(&access, "cube", "referenced")
            .await
            .unwrap();
        // The legacy descriptor is now discoverable, but discovery alone must
        // never upgrade or clean it without configured-repository validation.
        let pending = store
            .stale_skill_publications(&access, "cube", 0)
            .await
            .unwrap();
        assert_eq!(
            pending
                .iter()
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>(),
            vec!["legacy"]
        );
        assert_eq!(state(&store, "legacy").await, "pending");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn final_file_publication_and_recovery_share_the_writer_lock() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("locked.sqlite");
        let (store, access, entry) = fixture(&path).await;
        store
            .register_skill_publication(
                &access,
                "cube",
                &entry.id,
                "locked",
                &serde_json::json!({"filename":"locked.zip","publish_protocol":"sqlite-fenced-v1"}),
            )
            .await
            .unwrap();
        let recovery = SqliteMemoryStore::new(&path).await.unwrap();
        let entered = std::sync::Arc::new(tokio::sync::Notify::new());
        let signal = entered.clone();
        let (release, wait) = std::sync::mpsc::channel();
        let publish_access = access.clone();
        let archive = dir.path().join("locked.zip");
        let destination = archive.clone();
        let publishing = tokio::spawn(async move {
            store
                .publish_skill_publication(&publish_access, "cube", "locked", move || {
                    signal.notify_one();
                    wait.recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    std::fs::write(destination, b"published").map_err(DatabaseError::Io)
                })
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let cleanup_access = access.clone();
        let mut cleaning = tokio::spawn(async move {
            recovery
                .claim_stale_skill_publication_cleanup(&cleanup_access, "cube", "locked", i64::MAX)
                .await
        });
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(30), &mut cleaning)
                .await
                .is_err()
        );
        assert!(!archive.exists());
        release.send(()).unwrap();
        publishing.await.unwrap().unwrap();
        assert!(cleaning.await.unwrap().unwrap());
        assert_eq!(std::fs::read(&archive).unwrap(), b"published");
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(state(&store, "locked").await, "cleaning");
        std::fs::remove_file(&archive).unwrap();
        store
            .finish_skill_publication(&access, "cube", "locked", false)
            .await
            .unwrap();
        assert!(
            store
                .publish_skill_publication(&access, "cube", "locked", || panic!(
                    "late publication must not run"
                ))
                .await
                .is_err()
        );
        assert!(!archive.exists());
    }

    async fn fixture(
        path: &std::path::Path,
    ) -> (SqliteMemoryStore, MemoryAccessContext, MemoryEntry) {
        let store = SqliteMemoryStore::new(path).await.unwrap();
        let session = poem_protocol::SessionId::new("skill-publication").unwrap();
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
        let mut entry = MemoryEntry::new(
            session,
            crate::MemoryScope::Project,
            "skill".into(),
            "generated".into(),
        )
        .with_ownership("workspace", Some("owner".into()), None);
        entry.metadata = serde_json::json!({"mem_cube_id":"cube","memory_type":"SkillMemory"});
        (store, access, entry)
    }

    async fn state(store: &SqliteMemoryStore, publication: &str) -> String {
        sqlx::query_scalar("SELECT state FROM memos_skill_publications WHERE publication_id=?")
            .bind(publication)
            .fetch_one(&store.pool)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn publication_intent_survives_reopen_and_receipt_is_atomic_with_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("skills.sqlite");
        let (store, access, entry) = fixture(&path).await;
        store
            .register_skill_publication(
                &access,
                "cube",
                &entry.id,
                "publication",
                &serde_json::json!({"filename":"trusted.zip"}),
            )
            .await
            .unwrap();
        drop(store);
        let store = SqliteMemoryStore::new(&path).await.unwrap();
        assert_eq!(state(&store, "publication").await, "pending");
        sqlx::raw_sql("CREATE TRIGGER fail_skill_receipt BEFORE UPDATE ON memos_skill_publications WHEN NEW.state='committed' BEGIN SELECT RAISE(ABORT,'receipt unavailable'); END;").execute(&store.pool).await.unwrap();
        assert!(
            store
                .save_memories_in_cube(&access, "cube", vec![entry.clone()])
                .await
                .is_err()
        );
        assert!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[entry.id.clone()])
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(state(&store, "publication").await, "pending");
        sqlx::raw_sql("DROP TRIGGER fail_skill_receipt")
            .execute(&store.pool)
            .await
            .unwrap();
        // Failure after receipt staging must also roll the receipt back.
        sqlx::raw_sql("CREATE TRIGGER fail_skill_memory BEFORE INSERT ON memories BEGIN SELECT RAISE(ABORT,'memory unavailable'); END;").execute(&store.pool).await.unwrap();
        assert!(
            store
                .mutate_memory_batch_with_graph_context(
                    &access,
                    &[entry.clone()],
                    &[],
                    None,
                    Some("cube"),
                    &[],
                    &[],
                    false,
                    None
                )
                .await
                .is_err()
        );
        assert_eq!(state(&store, "publication").await, "pending");
        sqlx::raw_sql("DROP TRIGGER fail_skill_memory")
            .execute(&store.pool)
            .await
            .unwrap();
        store
            .mutate_memory_batch_with_graph_context(
                &access,
                &[entry.clone()],
                &[],
                None,
                Some("cube"),
                &[],
                &[],
                false,
                None,
            )
            .await
            .unwrap();
        assert_eq!(state(&store, "publication").await, "committed");
        assert!(
            !store
                .claim_skill_publication_cleanup(&access, "cube", "publication")
                .await
                .unwrap()
        );
        assert!(
            !store
                .finish_skill_publication(&access, "cube", "publication", false)
                .await
                .unwrap()
        );
        assert_eq!(
            store
                .get_memories_by_ids_in_cube(&access, "cube", &[entry.id.clone()])
                .await
                .unwrap()
                .len(),
            1
        );
        let mut replacement = entry.clone();
        replacement.id = uuid::Uuid::new_v4().to_string();
        replacement.value = "new version".into();
        store
            .register_skill_publication(
                &access,
                "cube",
                &replacement.id,
                "replacement",
                &serde_json::json!({"filename":"replacement.zip"}),
            )
            .await
            .unwrap();
        let saved = store
            .save_memories_in_cube(&access, "cube", vec![replacement])
            .await
            .unwrap();
        assert_eq!(saved[0].id, entry.id);
        let resolved: String = sqlx::query_scalar(
            "SELECT memory_id FROM memos_skill_publications WHERE publication_id='replacement'",
        )
        .fetch_one(&store.pool)
        .await
        .unwrap();
        assert_eq!(resolved, entry.id);
        assert_eq!(state(&store, "replacement").await, "committed");
    }

    #[tokio::test]
    async fn cleanup_fences_late_commits_and_preserves_retained_objects_and_acl() {
        let dir = tempfile::tempdir().unwrap();
        let (store, access, entry) = fixture(&dir.path().join("skills.sqlite")).await;
        store
            .register_skill_publication(
                &access,
                "cube",
                &entry.id,
                "cleanup",
                &serde_json::json!({"filename":"trusted.zip"}),
            )
            .await
            .unwrap();
        assert!(
            !store
                .finish_skill_publication(&access, "cube", "cleanup", false)
                .await
                .unwrap()
        );
        let mut intruder = access.clone();
        intruder.user_id = Some("intruder".into());
        assert!(
            store
                .claim_skill_publication_cleanup(&intruder, "cube", "cleanup")
                .await
                .is_err()
        );
        assert!(
            store
                .register_skill_publication(
                    &intruder,
                    "cube",
                    &entry.id,
                    "forged",
                    &serde_json::json!({})
                )
                .await
                .is_err()
        );
        assert!(
            store
                .claim_skill_publication_cleanup(&access, "cube", "cleanup")
                .await
                .unwrap()
        );
        assert!(
            store
                .save_memories_in_cube(&access, "cube", vec![entry.clone()])
                .await
                .is_err()
        );
        assert!(
            store
                .mutate_memory_batch_with_graph_context(
                    &access,
                    &[entry.clone()],
                    &[],
                    None,
                    Some("cube"),
                    &[],
                    &[],
                    false,
                    None
                )
                .await
                .is_err()
        );
        assert!(
            store
                .finish_skill_publication(&access, "cube", "cleanup", false)
                .await
                .unwrap()
        );
        assert!(
            store
                .save_memories_in_cube(&access, "cube", vec![entry.clone()])
                .await
                .is_err()
        );
        let mut retained = entry.clone();
        retained.id = uuid::Uuid::new_v4().to_string();
        retained.key = "retained".into();
        store
            .register_skill_publication(
                &access,
                "cube",
                &retained.id,
                "retained",
                &serde_json::json!({"filename":"caller.zip"}),
            )
            .await
            .unwrap();
        assert!(
            store
                .finish_skill_publication(&access, "cube", "retained", true)
                .await
                .unwrap()
        );
        assert!(
            !store
                .claim_skill_publication_cleanup(&access, "cube", "retained")
                .await
                .unwrap()
        );
        store
            .save_memories_in_cube(&access, "cube", vec![retained])
            .await
            .unwrap();
        assert_eq!(state(&store, "retained").await, "committed");
    }

    #[tokio::test]
    async fn concurrent_cleanup_and_commit_have_one_transactional_winner() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("skills.sqlite");
        let (store, access, template) = fixture(&path).await;
        let second = SqliteMemoryStore::new(&path).await.unwrap();
        for index in 0..12 {
            let mut entry = template.clone();
            entry.id = uuid::Uuid::new_v4().to_string();
            entry.key = format!("race-{index}");
            let publication = format!("race-{index}");
            store
                .register_skill_publication(
                    &access,
                    "cube",
                    &entry.id,
                    &publication,
                    &serde_json::json!({"filename":format!("{index}.zip")}),
                )
                .await
                .unwrap();
            let (cleaned, saved) = tokio::join!(
                second.claim_skill_publication_cleanup(&access, "cube", &publication),
                store.save_memories_in_cube(&access, "cube", vec![entry.clone()])
            );
            let claimed = cleaned.unwrap();
            assert_eq!(saved.is_ok(), !claimed);
            assert_eq!(
                state(&store, &publication).await,
                if claimed { "cleaning" } else { "committed" }
            );
            let rows = store
                .get_memories_by_ids_in_cube(&access, "cube", &[entry.id])
                .await
                .unwrap();
            assert_eq!(rows.len(), usize::from(!claimed));
        }
    }
}
